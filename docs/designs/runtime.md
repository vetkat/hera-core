# The runtime: configuration, the effect loop and `main`

* **Author:** Vetkat, drafted by Claude
* **Status:** In Review
* **Date:** 2027-01-02

--------------------------------------------------------------------------------

## Overview

The core has four parts that work and that nothing connects: the router (`decide`), the plugin
socket, the Matrix transport and the property store. This design is task T12 of the
[implementation plan](../superpowers/plans/2026-06-26-hera-core.md). It adds the three parts
that make one program of them:

* `config.rs` reads the configuration from environment variables.
* `runtime.rs` is the loop that takes each `Input`, calls `decide`, and performs each `Action`
  that the router returns.
* `main.rs` is the binary `hera`. It builds the real parts and starts the loop.

The plan for T12 is out of date in several places. Four notes under
[its heading](../superpowers/plans/2026-06-26-hera-core.md#task-12-config--runtime-glue-the-effect-loop--mainrs)
list them:

* The configuration has an access token and no password.
* The loop must not wait for the homeserver.
* The runtime uses the trait `PluginSocket`.
* The list of rooms is an allow-list.

This design replaces the text of the plan for T12.

### Terms

* **Input**: something that happened, such as a request of a plugin or a Matrix message.
* **Action**: what the router wants done, such as "send these bytes to connection 3". The
  router does no I/O. The runtime performs the actions.
* **Effect traits**: `PluginSocket`, `MatrixTransport` and `PropertyStore`. The runtime talks
  to the outside only through them, so a test gives it fakes.
* **Response**: the answer of the core to one request of a plugin. Its field `did` holds the
  name of the action of the request, such as `property`. It is not a number of the request:
  two responses to `property` requests have the same `did`.
* **Manual login**: the operator logs the bot in once by hand and gets a device id and an
  access token. The [design of the transport](matrix-transport.md) describes it.

## The Problem

1. The loop must not wait for the homeserver. `MatrixTransport::send` and `members` can take
   30 seconds each. A loop that waits for them gives no plugin an answer in that time.
2. The messages of one plugin must reach a room in the order in which the plugin sent them.
3. The router cannot log. The operator must still see a `hello` that ends in a close. The
   operator must also see a configuration that makes the bot silent: an empty list of rooms,
   or an empty command prefix.
4. The secrets of the configuration must not reach a log.
5. Each rule must have a test that uses no network, no disk and no real clock. The tests run
   on the paused clock of `tokio`.

## Goals

1. `Config::from_env()` gives a checked configuration or an error that names the variable.
2. `runtime::run` owns the `RouterState` and performs each action.
3. A stall of the homeserver does not stop the answers to plugins.
4. The binary `hera` starts from the environment and ends with an error code when it cannot
   run.
5. The runtime has tests with `MemStore`, `FakeMatrix` and a fake socket. One more test sends
   500 messages through the real socket server on an in-memory stream.

## Non-Goals

* A configuration file. Environment variables fit a container and a SOPS secret.
* A change of configuration while the bot runs.
* A limit on the rate of one plugin, and a limit on the age of a waiting send. Both need more
  than this task: see Risks.
* The deploy manifests. T16, the task for the deployment.
* A test of `main`. It only builds the real parts.

## Open Questions

For the maintainer. None blocks the build: each has a default that the build uses.

1. **The default listen address** is `127.0.0.1:7878`. Is another port wanted?
2. **Is a `members` response that comes late acceptable?** See "The order of responses". It
   is a rule of the protocol that a plugin author sees. The alternative is Alternative B.
3. **Is a token of at least 32 characters acceptable?** See the rules of the configuration.

## Critical User Journeys (CUJs)

### CUJ 1: A plugin counts messages

* **Given** a running bot with the room `!r:hs` in `HERA_ROOMS`.
* **When** a plugin connects, sends `hello`, subscribes to `MESSAGE`, and a user writes in the
  room.
* **Then** the plugin gets the event. It sends `property set count 1` and gets `ok`. A later
  `property get count` gives `1`.
* **Covered by:** `a_plugin_gets_a_message_and_uses_the_store`.

### CUJ 2: The homeserver does not answer

* **Given** a transport for tests whose `send` waits until the test lets it go (a gate). A plugin sent a message, so one `send` waits.
* **When** another plugin sends `property get`.
* **Then** that plugin has its response while the `send` still waits.
* **Covered by:** `a_send_that_waits_does_not_stop_the_loop`.

### CUJ 3: An operator forgets the rooms

* **Given** no `HERA_ROOMS`.
* **When** the bot starts.
* **Then** it runs, and logs a warning that it works in no room.
* **Covered by:** `an_empty_list_of_rooms_gives_a_warning`.

### CUJ 4: A room is busy

* **Given** a plugin that reads, and that subscribes to `MESSAGE`.
* **When** 500 messages come from Matrix with no pause.
* **Then** the plugin gets 500 events in the order of the messages, and its connection stays.
* **Covered by:** `a_burst_of_500_messages_reaches_a_plugin_that_reads`. It uses the real
  socket server on `tokio::io::duplex`, a stream in memory.

## Technical Plan (Architecture)

The types `Input`, `Action`, `MatrixAction` and `PropertyOp` are in `input.rs` and `action.rs`
of `crates/hera-core/src`. The three effect traits are in `traits.rs`.

### Configuration

```rust
pub struct Config {
    pub matrix: MatrixConfig,          // of matrix.rs; its Debug text hides its secrets
    pub plugin_token: String,
    pub property_db: PathBuf,
    pub listen_addr: SocketAddr,
    pub admins: BTreeSet<String>,
    pub rooms: BTreeSet<String>,
    pub command_prefix: String,
}
impl Config {
    pub fn from_lookup(get: impl Fn(&str) -> Lookup) -> Result<Config, ConfigError>;
    pub fn from_env() -> Result<Config, ConfigError>;
    pub fn warnings(&self) -> Vec<String>;
    pub fn router_state(&self) -> RouterState;
}
pub enum Lookup { Absent, NotText, Value(String) }
```

`from_lookup` is a pure function. `from_env` calls it with `std::env::var`. The tests give
a map. `router_state` copies the token, the prefix, the admins and the rooms. It leaves
`RouterState::config` empty: each plugin can read that map.

| Variable | Needed | Meaning and check |
| --- | --- | --- |
| `HERA_HOMESERVER_URL` | yes | The URL of the homeserver. Not checked here: `MatrixClient::connect` refuses a bad one. |
| `HERA_USER_ID` | yes | The Matrix id of the bot. It must parse as a user id. |
| `HERA_DEVICE_ID` | yes | The device id of the manual login. |
| `HERA_ACCESS_TOKEN` | yes | The access token of the manual login. |
| `HERA_STORE_DIR` | yes | The directory of the store of `matrix-sdk`. |
| `HERA_STORE_PASSPHRASE` | yes | The passphrase of that store. |
| `HERA_RECOVERY_KEY` | no | The recovery key of the account. With it, a new device gets the cross-signing keys. |
| `HERA_PLUGIN_TOKEN` | yes | The token that a plugin gives in `hello`. See the rule below. |
| `HERA_PROPERTY_DB` | yes | The path of the SQLite file of the property store. |
| `HERA_LISTEN_ADDR` | no | The address for plugins. It must parse as a socket address. Default `127.0.0.1:7878`. |
| `HERA_ADMINS` | no | Matrix ids, with commas between them. Each must parse as a user id. |
| `HERA_ROOMS` | no | Room ids, with commas between them. Each must parse as a room id, which starts with `!`. |
| `HERA_COMMAND_PREFIX` | no | Default `!`. |

The rules:

* A needed variable that is absent or empty is an error.
* A variable that is not needed and is empty counts as absent. One exception:
  `HERA_COMMAND_PREFIX` that is set and empty gives an empty prefix. Then the router
  dispatches no command. `warnings` reports it.
* A value that is not UTF-8 is an error.
* The reader removes the spaces around an entry of a list, and it drops an empty entry. One
  bad entry fails the configuration.
* The parsers of `matrix-sdk` check the ids (`UserId::parse`, `RoomId::parse`).
* **The token** has 32 to 1024 bytes. Each byte is printable ASCII, and not a space, `"` or
  `\`. So the token has the same bytes in JSON, and a line end from a secret file makes the
  token not valid.
  The payload of a `hello` is at most 4096 bytes (`MAX_FIRST_FRAME` in `socket.rs`), so more
  than 3000 bytes are left for the plugin id and the JSON around it. The check is the pure
  function `valid_token(&[u8]) -> bool`.
* The `Debug` text of `Config` shows no plugin token. `MatrixConfig` hides its three secrets.

The errors. The `Display` text names the variable and never a value of a secret.

| `ConfigError` | Text |
| --- | --- |
| `Missing(name)` | `NAME is not set` |
| `NotText(name)` | `NAME is not valid UTF-8` |
| `Invalid(name, reason)` | `NAME is not valid: REASON` |

The reasons: `not a Matrix user id`, `not a room id`, `not a socket address`, and for the
token `it must have 32 to 1024 printable ASCII characters, with no space, quote or backslash`.

The warnings, as `warnings` gives them:

* `HERA_ROOMS is empty: the bot works in no room`
* `HERA_COMMAND_PREFIX is empty: commands are off`
* `HERA_LISTEN_ADDR is not a loopback address: the plugin protocol has no encryption`

### The loop

```text
socket server ─┐                      ┌─> PluginSocket (send, close)
               ├─> Input ─> decide ─> ├─> PropertyStore, then PluginSocket
Matrix sync  ──┘            (state)   └─> Matrix queue ─> worker ─> MatrixTransport
```

```rust
pub struct Effects {
    pub socket: Arc<dyn PluginSocket>,
    pub matrix: Arc<dyn MatrixTransport>,
    pub store: Arc<dyn PropertyStore>,
}
pub async fn run(state: RouterState, inbound: mpsc::Receiver<Input>, effects: Effects);
```

`run` takes inputs until the channel closes. For each input it calls `decide` and performs
the actions in their order:

| Action | What the loop does |
| --- | --- |
| `ToPlugin(conn, frame)` | `socket.send(conn, frame)`. It returns at once. |
| `CloseConnection(conn)` | `socket.close(conn)`. |
| `Property { conn, did, op }` | It waits for the store, builds the response, and sends it. |
| `Send { conn, did, action }` | A send that a plugin asked for. It puts the action in the Matrix queue, and sends the response: `ok`, or `busy` when the queue is full. |
| `Matrix(action)` | A send of the router itself, such as the refusal of a command. It puts the action in the Matrix queue. |
| `MembersQuery { conn, did, room }` | It puts the query in the Matrix queue. |

`socket.send` to a connection that ended does nothing, and a full queue of a plugin closes
that connection. Both are rules of `PluginSocket`. The socket server gives each connection
a number from a counter that only goes up, so a late response never reaches another plugin.

After each input the loop gives other tasks a turn (`tokio::task::yield_now`). It costs
little, and on a runtime with one thread it lets the tasks of the socket write. CUJ 4 checks
the result on the runtime of the tests, which has one thread. `main` uses the runtime with
more threads, where the tasks of the socket run at the same time as the loop.

When the input channel is full (1024 entries), the socket tasks and the sync wait. That is
the back-pressure on plugins and on Matrix.

### The Matrix queue

The worker takes the entries of the queue one at a time and calls `MatrixTransport`. So the
sends keep their order, and the loop does not wait.

* The worker is part of the future of `run`: `run` joins the loop and the worker, and starts
  no task. If the caller drops `run`, the worker stops. When the input channel closes, the loop
  closes the queue, the worker performs what is left, and `run` returns.
* The queue holds at most 64 entries.
* The loop answers a `Send`. `ok` means that the action is in the queue. It does not mean
  that the action reached the room. When the queue is full, the response is the failure
  `busy`, and the plugin can try again. So no plugin gets `ok` for a send that the bot then
  drops.

  The router of T8 gave `ok` itself, before the send. It now returns `Send`, which names the
  connection, and the runtime gives the response.
* When the queue is full, a `MembersQuery` gets the failure response `busy` too. The loop
  drops a `Matrix` action of the router, with a warning in the log: no plugin asked for it.
* The worker logs an error of `send`. The plugin has its `ok` already.
* The worker sends the response to `members`. On an error of the transport it sends the
  failure response `members failed`.
* The worker still performs a query of a connection that ended, and its response goes
  nowhere. The worker still sends a send of a connection that ended: the plugin got its `ok`.

**Why one worker.** Two sends at the same time can reach a room in the wrong order. The cost
of one worker: a send that waits 30 seconds holds each send after it. The 30 seconds are the
limit of one request in `matrix.rs`.

### The property store in the loop

The loop waits for the store. The store is a local SQLite file. The gain: the response to
a `property` request comes in the order of the requests, with no queue. The cost: a slow
disk, or a `keys` call over many keys, slows the loop.

The function that builds the response is pure:

```rust
enum StoreResult { Done, Value(Option<String>), Keys(Vec<String>), Failed }
enum MembersFailure { Busy, Failed }
fn property_response(did: &str, result: StoreResult, plugin_id: &str) -> Response;
fn members_response(did: &str, room: &str, result: Result<Vec<String>, MembersFailure>) -> Response;
```

The loop owns the state, so it reads the plugin id of the connection there. If the connection
is not in the state, the loop performs nothing for the action.

### The responses that the runtime builds

The tests compare parsed JSON, so the order of the fields is not part of the rule.

| Case | Frame payload |
| --- | --- |
| `property get`, key exists | `{"did":"property","success":true,"value":"1"}` |
| `property get`, no such key | `{"did":"property","success":true,"value":null}` |
| `property set`, `delete` | `{"did":"property","success":true}` |
| `property keys` | `{"did":"property","success":true,"keys":["count"]}` |
| an error of the store | `{"did":"property","success":false,"error":"store error"}` |
| `members` | `{"did":"members","success":true,"room":"!r:hs","members":["@a:hs","@b:hs"]}` |
| `members`, error of the transport | `{"did":"members","success":false,"error":"members failed","room":"!r:hs"}` |
| `members`, full queue | `{"did":"members","success":false,"error":"busy","room":"!r:hs"}` |
| `message` and the other sends, in the queue | `{"did":"message","success":true}` |
| `message` and the other sends, full queue | `{"did":"message","success":false,"error":"busy"}` |

* `keys` gives each key with `<plugin_id>.` removed from the front. A key that does not have
  that prefix is left out. The store never gives one.
* `members` gives the ids sorted by bytes.
* A response that is larger than a frame (`MAX_FRAME`, 1 MiB) becomes the failure response
  `response too large`. The router has this rule in its function `reply`. The runtime uses
  the same function, made visible in the crate, and does not copy it. If the codec cannot
  encode a response at all, `reply` gives a close of the connection.

### The order of responses

A plugin gets the responses to its requests in the order of the requests, with one exception.
A `members` response comes when the homeserver answered, or at once with `busy`. Responses
to later requests can come before it. Each `members` response names its room, and a plugin
pairs it with its request by the room.

### What the loop logs

* A `hello` that ends in a close, at `warn`, with the connection number and the plugin id.
  The pure function `hello_plugin_id(&Input, token) -> Option<(ConnId, String)>` reads the
  input before `decide` takes it: the action is `hello`, and the id is the second parameter.
  The loop logs when the actions have `CloseConnection` for that connection.

  The id is text of a peer that did not prove the token. So the log shows it only when it passes
  `valid_plugin_id`, has at most 64 characters (`char` values) and is not equal to the token.
  The log prints it in quotes with control characters escaped. In each other case the log
  shows `<invalid>`.
* A dropped Matrix action, an error of the transport, an error of the store, at `warn`. These
  lines name the kind of action and the room. They never print an action, a value or the
  state: those hold message text, property values and the token. They show the first 200
  characters of the error, in quotes with control characters escaped. The reason: an error of
  the transport can repeat text of a plugin, such as an event id that is not valid.
* The log level comes from the variable `RUST_LOG` of `tracing-subscriber`. The default is
  `info`.

The tests check `hello_plugin_id`. They do not read the log lines.

### `main`

1. Start `tracing-subscriber`.
2. `Config::from_env()`.
3. Log each text of `Config::warnings()`.
4. Open the property store. Connect the Matrix client. Bind the listener.
5. Make the input channel (1024 entries) and the state with `Config::router_state`.
6. The binary has the name `hera` (a `[[bin]]` entry in the manifest of the crate). The
   wait for signals needs the feature `signal` of `tokio`.
7. Run and end when one ends: `run`, the sync (`run_sync`), the socket server, and the wait
   for SIGINT or SIGTERM. A container stops a process with SIGTERM, and a process with
   number 1 has no default action for it.

| Cause of the end | Exit code | Printed |
| --- | --- | --- |
| SIGINT or SIGTERM | 0 | a log line at `info` |
| An error of the configuration | 2 | the text of the `ConfigError` |
| The store, the Matrix client or the listener does not start | 1 | the error |
| The sync ends | 1 | its error |
| The loop or the socket server ends | 1 | a line that names the part |

Code 2 tells the operator that a start again will not help.

### Verification

No new Kani harness. `valid_token` and the removal of the key prefix are checks of
a configuration value and of a response. They are not safety rules between plugins. Unit tests
check them. The limits 64 and 1024 are sizes of queues, with a test for a full Matrix queue.

The router does not change, so the state walk does not change. `docs/verification.md` gets
the runtime in its list of parts with unit tests only.

## Alternatives Considered

### Alternative A: The loop waits for each action

* **Pros:** the simplest loop. Each response is in order.
* **Cons:** a stall of the homeserver stops the bot for each plugin.
* **Reason for Rejection:** Problem 1.

### Alternative B: One queue and one worker for each connection

Each action for a plugin goes through the worker of its connection.

* **Pros:** the response to `members` is in order too. One plugin cannot fill the queue of
  another.
* **Cons:** up to 64 workers and queues (the socket server allows 64 connections), and a rule
  for a full queue in each. Sends of two plugins to one room lose their order.
* **Reason for Rejection:** more parts than the problem needs now. See the next alternative
  for the smaller step.

### Alternative B2: A limit for each connection inside the one queue

The loop counts the waiting sends of each connection, and answers `busy` above a limit.

* **Pros:** one plugin cannot fill the queue of the others.
* **Cons:** a counter for each connection, which the loop and the worker share.
* **Reason for Rejection:** not rejected. The maintainer decided on 2027-01-02: build the
  `busy` response now, and build this limit if the `busy` response is not enough. Issue 48
  keeps it. The sign that we need it: plugins get `busy` because of another plugin.

### Alternative C: The property store in the queue too

* **Cons:** the response to a `property` request then comes after later direct responses.
* **Reason for Rejection:** the store is local.

## Risks & Mitigations

* **The Matrix queue fills while the homeserver works.** The loop fills the queue faster than
  the homeserver takes a send. A plugin that sends fast, or a homeserver that limits the rate,
  fills 64 entries. Then each plugin gets `busy` for its sends, also the plugins that send
  little. *Mitigation:* the plugin knows, and can try again. Alternative B2 is the next step
  if this happens.
* **`ok` is not a receipt.** A send that is in the queue can still fail at the homeserver, and
  only the log shows that. *Mitigation:* the changelog and the protocol text say what `ok`
  means.
* **A homeserver that is down holds the queue.** With 64 entries of 30 seconds, a waiting
  send can go out 32 minutes late. *Mitigation:* the small queue. A limit on the age of an
  entry needs a clock in the runtime: Future Improvements.
* **A peer fills the log.** A peer with no token can send `hello` again and again, and each
  gives a line at `warn`. *Mitigation:* the socket server allows 64 connections, and the port
  is for plugins only. A limit on the rate of log lines needs a clock: Future Improvements.
* **A slow disk slows the loop.** *Mitigation:* none now.
* **`main` has no test.** *Mitigation:* it has no branch but the error paths. The CI job of
  T16 starts the binary against a throwaway homeserver. The test of T14 runs the loop with
  the reference plugin, but not `main`.
* **The sync ends with an error and the bot ends.** *Mitigation:* the deployment starts it
  again. T16.
* **The token is in `RouterState`, which has a derived `Debug`.** *Mitigation:* the runtime
  never prints the state. A type for the token that hides it is a change of the router: Future
  Improvements.

## Future Improvements

* A limit for each connection in the Matrix queue (Alternative B2, issue 48).
* A limit on the age of a waiting send, and on the rate of log lines, with a clock that the
  tests can set.
* A type for the plugin token whose `Debug` text hides it.
* A protocol ping for plugins that hang.

--------------------------------------------------------------------------------

## Detailed Implementation Plan

The plan is in [`2027-01-02-runtime.md`](../superpowers/plans/2027-01-02-runtime.md).
