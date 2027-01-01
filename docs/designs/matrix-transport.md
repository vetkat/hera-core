# Matrix transport (T11)

* **Author:** Vetkat, drafted by Claude
* **Status:** Accepted
* **Date:** 2027-01-01

--------------------------------------------------------------------------------

## Overview

Hera is a chat bot for Matrix. It has a core, which is one process, and plugins, which are
separate processes. The part of the core that decides what to do is the router. The router is
pure: its function `decide` takes the router state and one `Input` value, and returns a list of
`Action` values. A
second part, the runtime, will perform the actions through three effect traits. Two exist:
`PropertyStore` and `PluginSocket`. This design adds the third, `MatrixTransport`, and the code
behind it.

The transport has two directions. Inbound: it turns what happens in Matrix rooms (a message, a
reaction, a redaction) into `Input::Matrix` values for the runtime. Outbound: it performs a
`MatrixAction` of the router (send a message, a reply, a reaction, a redaction) and gives the
members of a room. The real implementation, `MatrixClient`, uses the crate `matrix-sdk` (the
SDK), which implements the Matrix protocol and end-to-end encryption. A fake implementation,
`FakeMatrix`, records the calls, for the tests of the runtime.

This is T11, task 11 of the [implementation plan](../superpowers/plans/2026-06-26-hera-core.md)
(heading "Task 11") and [issue #4](https://github.com/vetkat/hera-core/issues/4). The runtime is
T12. T14 is the ping plugin and the test of the full loop. T15 is the machine-checked proofs of
the router. T16 is the deployment and the manual test against a real homeserver: the bot runs as
one container in Kubernetes, which starts it again when the process ends. The data of the bot is
on a volume. Its access token, store passphrase and recovery key are in a Kubernetes Secret.

### Terms

* **Homeserver**: the server that holds an account and its rooms.
* **Event**: one item in a room, such as a message. Each has an event id, a sender and a time
  stamp, `origin_server_ts`, which the homeserver of the sender sets.
* **Sync**: the request with which a Matrix client gets new events. The client keeps its
  position, so a client that was away gets what it missed.
* **Link**: the connection of the bot to the homeserver. The link is up when the last sync
  worked, and down when it failed. Before the first sync the link counts as up, because
  `connect` reached the homeserver.
* **Reaction**: an event that adds an emoji to another event (relation `m.annotation`).
* **Redaction**: an event that deletes another event.
* **Edit**: a new message that replaces an old one (relation `m.replace`).
* **Reply**: a message that points at another message (relation `m.in_reply_to`).
* **Thread**: a chain of messages under one root event. The main timeline is the rest of the
  room.
* **Message type**: `m.text` is plain text from a person. `m.notice` is text from a bot.
  `m.emote` is a text that describes what the sender does. `m.image` is a picture.
* **Device**: one installation of a Matrix client for an account, with a device id and its own
  encryption keys. In an encrypted room, the clients of the other members encrypt each message
  for the devices of the members. A login without a device id makes a new device. A login with
  the id of a device that exists uses that device again.
* **Access token**: the secret that a login gives. The client sends it with each request.
* **Cross-signing**: keys of the account that sign its devices, so other users see a device as
  verified.
* **Recovery key**: a secret with which a device gets the cross-signing keys from the
  homeserver.
* **SDK client**: the type `matrix_sdk::Client`. **SDK store**: the SQLite files in which the
  SDK keeps the room state, the position of the sync and the encryption keys of the device. It
  is not the property store.

The [Matrix client-server specification](https://spec.matrix.org/latest/client-server-api/) has
the rest.

## The Problem

The plan gives the trait and says that the body follows the current `matrix-sdk`. It leaves these
points open.

1. **The version of the SDK and of SQLite.** Cargo allows one crate that links SQLite in a build.
   Before this task, the property store pinned `rusqlite` 0.32. The current `matrix-sdk` is
   0.21.0, and `matrix-sdk-sqlite` 0.21.0 requires `rusqlite` 0.43 (crates.io, 2027-01-01).
2. **What a bot must not react to.** The SDK delivers every event of every room: the messages of
   the bot itself, messages that were sent while the bot was stopped, and edits of old messages.
   A bot that gives all of these to its plugins has three faults. It answers itself. It runs old
   commands after a restart or after a network fault. It runs a command again when the sender
   edits the message.
3. **The device.** A login with a password and no device id makes a new device each time. The
   other clients encrypt for a device, not for an account, so the bot must be the same device
   after each restart. The maintainer does not want the password of the account in the
   configuration of the bot.
4. **Tests.** The project rule says that tests never use the real network. No homeserver exists
   in CI. So CI cannot test the code that talks to a homeserver. This design calls that code the
   real path, and puts as many rules as possible outside it.

## Goals

* The trait `MatrixTransport`, which the runtime uses, and a fake that records calls.
* A `MatrixClient` that keeps its device over restarts, reads and sends in encrypted rooms and
  in rooms without encryption, and gives the runtime `Input::Matrix` values.
* The rules of what becomes an input, and of how an action becomes a Matrix event, are pure
  functions with tests.
* The runtime gets no input for an event that the bot sent.
* The runtime gets no input for an event whose time stamp differs more than `MAX_AGE` (two
  minutes) from the clock of the host.
* `cargo build` and the tests pass with one version of SQLite for the SDK store and the property
  store.

## Non-Goals

* **The runtime and the configuration from the environment.** T12. This design defines the
  values that `MatrixClient` needs, as a struct. T12 fills it.
* **A test against a homeserver.** The manual test of T16 is the only test of the real path. See
  Risks.
* **Joining rooms.** The operator invites the bot. The operator then accepts the invitation for
  the account of the bot, with another Matrix client, before the first start. The bot does not
  accept invitations.
* **Setting up cross-signing and the recovery key.** The runbook of T16 does that once, by hand.
  `MatrixClient` only uses a recovery key that exists.
* **Message types other than `m.text`.** Images, files, notices and emotes give no input. An
  edit gives no input.
* **A send queue that survives a restart.** `send` returns an error to the caller and does not
  try again.
* **A reply in a thread.** `MatrixAction::Reply` has no thread, so a reply to a message in a
  thread goes to the main timeline of the room. See Future Improvements.
* **Removing the quoted text from a reply.** Some clients put the text of the old message, in
  lines that start with `>`, before the body of a reply. The body goes to the router as it is,
  so a command that a user sends as a reply from such a client is not seen as a command.
* **A crate of its own for the transport.** See Alternative G.

## Open Questions

* **Is two minutes the right value of `MAX_AGE`?** A larger value runs more old commands after a
  network fault. A smaller value loses more commands during a restart.

## Critical User Journeys (CUJs)

### CUJ 1: A user sends a command in an encrypted room

* **Given**: the bot runs and is a member of the room.
* **When**: a user sends the text `!ping`.
* **Then**: the runtime gets `Input::Matrix(MatrixInput::Message { … })` with the room, the
  sender, the body and the event id.
* **Covered by**: inbound cases 1 and 2. Only the manual test of T16 covers the decryption by
  the SDK.

### CUJ 2: A plugin answers

* **Given**: the router returned `MatrixAction::Reply { room, in_reply_to, body }`.
* **When**: the runtime calls `send` with it.
* **Then**: the room gets a text message that is a reply to that event.
* **Covered by**: outbound case 3 for the content of the event, case 6 for an id that is not
  valid. Only T16 covers that the event reaches the room.

### CUJ 3: The bot restarts

* **Given**: the bot ran before. While it was stopped, a user sent one command ten minutes ago
  and one command ten seconds ago.
* **When**: the bot starts.
* **Then**: it is the same device as before, so the other clients still encrypt for it. The
  runtime gets `MatrixInput::Connected` first, then the newer command, and not the older one.
* **Covered by**: inbound case 8 for the age rule. Only T16 covers that the device is the same
  and that `Connected` comes first.

### CUJ 4: The bot does not answer itself

* **Given**: a plugin that repeats each message.
* **When**: the bot sends a message to the room, and the homeserver delivers it back to the bot.
* **Then**: the runtime gets no input for it.
* **Covered by**: inbound case 3, and cases 6 and 7 for the reactions and redactions of the bot.

### CUJ 5: The network fails and comes back

* **Given**: the bot runs, and authenticated plugins are connected.
* **When**: several syncs fail, and then a sync works.
* **Then**: the runtime gets `Disconnected` once and then `Connected` once.
* **Covered by**: link cases 1 to 3. Only T16 covers that a sync fails when the network does.

### CUJ 6: A test of the runtime

* **Given**: a test of T12 with a `FakeMatrix`.
* **When**: the test calls `send(a)` and `members(room)` on the fake, as the runtime will.
* **Then**: the fake holds `a` in its list, and gives the members that the test set. A test can
  also make the fake fail.
* **Covered by**: fake cases 1 to 3.

### Tests outside the CUJs

Inbound cases 4, 5 and 9, outbound cases 1, 2, 4 and 5, and config case 1.

## Technical Plan (Architecture)

```mermaid
flowchart LR
    HS[homeserver] -- sync --> SDK[SDK client]
    SDK -- events --> T[pure functions]
    T -- Input::Matrix --> R[runtime, T12]
    R -- "send, members" --> M[MatrixClient]
    M -- pure function --> SDK
    SDK -- requests --> HS
```

The new module `matrix.rs` has two parts: the pure functions (events to inputs, the state of the
link, actions to requests), and `MatrixClient`. The trait and `FakeMatrix` are in `traits.rs`,
which names no type of the SDK.

### The trait

```rust
#[async_trait]
pub trait MatrixTransport: Send + Sync {
    async fn send(&self, action: MatrixAction) -> anyhow::Result<()>;
    async fn members(&self, room: &str) -> anyhow::Result<Vec<String>>;
}
```

* `send` performs one action. It returns an error when the action names a room id or an event
  id that is not valid, when the bot is not joined to the room, when the homeserver refuses the
  event, and when the homeserver does not answer in `SEND_TIMEOUT` (30 seconds). After that last
  error the result is not known: the event can still reach the room. The caller logs the error.
  The error does not stop the bot. `SEND_TIMEOUT` is the limit for the whole call, with the
  tries of the SDK inside it.
* `members` gives the Matrix ids of the users who are joined to the room, in no fixed order. It
  can ask the homeserver, with the same time limit. It returns an error for a room id that is
  not valid, and for a room that the bot is not joined to.

Both calls can take up to `SEND_TIMEOUT`. A caller that must go on with other work in that time
must not wait for them in its main loop. This is a rule for the runtime; T12 chooses how.

The plan also has `joined_rooms`. No action of the router needs it: the router answers the
plugin request `rooms` from its own state. So the trait does not have it.

### Versions

* `matrix-sdk` = `0.21`, in the form of the other dependencies of the workspace: any 0.21.x,
  with the exact version (0.21.0) in `Cargo.lock`, which is in the repository. The plan asks for
  an exact version; the lock file gives that, and Dependabot can still propose 0.21.1. It has
  `default-features = false` and the features `e2e-encryption`, `sqlite` and `rustls-aws-lc-rs`.
  The last one selects a TLS library that is built from C source, so the image needs no OpenSSL,
  and the build stage needs a C compiler. On some targets that library also needs `cmake`; T16
  checks this for the image.
* `rusqlite` moves from `0.32` to `0.43`, still with `bundled`. The tests of the property store
  run unchanged.
* `Cargo.lock` grows from 63 to 414 packages. See Risks.

The author compiled a prototype with the calls of the SDK that this design names, against these
versions and with the Rust version of the workspace (1.101). The repository does not contain the
prototype.

The author also ran the device part of the prototype once, by hand, against a Synapse homeserver
in a container on the same machine (2027-01-01). One login with `curl` and a fixed device id gave
an access token. A bot built from the calls below ran twice with that token and the same SDK
store. Both runs had the same device id and the same device key. A second user sent messages to
an encrypted room the whole time. The second run decrypted the messages that were sent while the
bot was stopped, and the second user saw one device of the bot. This run is not part of the test
suite.

The calls:

| Step | Call |
| --- | --- |
| Build the SDK client | `Client::builder().homeserver_url(..).sqlite_store(dir, Some(passphrase)).request_config(RequestConfig::short_retry()).build()` |
| Restore the session | `client.restore_session(MatrixSession { meta: SessionMeta { user_id, device_id }, tokens: SessionTokens { access_token, refresh_token: None } })` |
| Check the token | `client.whoami()`, which gives the user id and the device id of the token |
| Own id | `client.user_id()` gives an `Option`; `None` is an error of `run_sync` |
| Wait for the setup of encryption | `client.encryption().wait_for_e2ee_initialization_tasks()` |
| Has the cross-signing keys | `client.encryption().cross_signing_status()` gives an `Option`; `None` counts as no keys; else `is_complete()` |
| Use the recovery key | `client.encryption().recovery().recover(key)` |
| Handlers | `client.add_event_handler`, with `OriginalSyncRoomMessageEvent`, `OriginalSyncReactionEvent`, `OriginalSyncRoomRedactionEvent`, `OriginalSyncRoomEncryptedEvent`, and `Room` as the second argument |
| Sync loop | `client.sync_with_result_callback(SyncSettings::default(), ..)`, which stops when the callback returns `LoopCtrl::Break` or an `Err` |
| Refused token | `error.client_api_error_kind()` gives `Some(ErrorKind::UnknownToken { .. })` |
| Rooms | `client.get_room(&room_id)`, `room.state() == RoomState::Joined`, `client.joined_rooms()` |
| Send | `room.send(content)`, `room.redact(&event_id, reason, None)` |
| Members | `room.members(RoomMemberships::JOIN)`, then `member.user_id()` |

### Inbound: from an event to an input

One pure function for the age rule, and one for each kind of event. Each of the three takes the
id of the room, the Matrix id of the bot, the current time in milliseconds since 1970, and the
event of the SDK. Each gives `Option<MatrixInput>`:

```rust
const MAX_AGE: Duration = Duration::from_secs(120);

fn is_current(now_ms: u64, event_ms: u64) -> bool;
fn message_input(room: &str, own: &str, now_ms: u64, event: &OriginalSyncRoomMessageEvent) -> Option<MatrixInput>;
fn reaction_input(room: &str, own: &str, now_ms: u64, event: &OriginalSyncReactionEvent) -> Option<MatrixInput>;
fn redaction_input(room: &str, own: &str, now_ms: u64, event: &OriginalSyncRoomRedactionEvent) -> Option<MatrixInput>;
```

The rules:

* An event whose sender is the bot gives `None`.
* The age rule: an event is current when its time stamp differs at most `MAX_AGE` from `now_ms`,
  before or after. An event that is not current gives `None`. The age rule applies after a
  restart and after a network fault, because in both cases the SDK delivers what the bot missed.
  The homeserver of the sender sets the time stamp. A homeserver that sets a false time stamp
  inside the limit gains nothing: it can as well send the command now. The limit after `now_ms`
  stops an event with a time stamp far in the future, which would else be input again each time
  the SDK store is new.
* A message gives an input only when its type is `m.text`. The function copies the body and the
  event id. `formatted_html` is the formatted body when the format is HTML. `thread_root` is the
  root event when the message is in a thread. A reply gives an input like any other message.
* An edit gives `None`.
* A reaction gives its target event and its key.
* A redaction gives the event that it redacts. In old room versions, the id of that event is at
  the top of the redaction. In new room versions, it is in the content. `redaction_input` reads
  the top first and then the content. If neither has the id, the result is `None`.

The functions do not read the clock. The handler reads `SystemTime::now()` and passes the value.

The SDK delivers the events of every room that the account is joined to. The transport gives all
of them to the runtime. The router does not compare the room with its list of rooms; that is a
known limit of the router.

### The state of the link

```rust
fn link_input(was_up: bool, sync_ok: bool) -> Option<MatrixInput>;
```

The router sends `Connected` and `Disconnected` on to the plugins, so each must come once for
each change. `link_input` gives `Connected` when the link was down and a sync worked,
`Disconnected` when the link was up and a sync failed, and `None` in the two other cases.
`run_sync` keeps `was_up` in a local variable.

`Disconnected` can come late. A sync is a request that waits up to 30 seconds for events, and
the SDK client gives it 30 seconds more before it fails. `connect` sets the SDK client to try
each request three times in all. So on a network that drops packets with no answer, the first
failed sync can come about three minutes after the fault. That is longer than `MAX_AGE`: when
the link comes back after such a fault, the age rule drops the commands that users sent at its
start.

### Outbound: from an action to a request

```rust
#[derive(Debug)]
enum Outgoing {
    Message(RoomMessageEventContent),
    Reaction(ReactionEventContent),
    Redaction { target: OwnedEventId, reason: Option<String> },
}

fn outgoing(action: &MatrixAction) -> anyhow::Result<(OwnedRoomId, Outgoing)>;
```

`outgoing` is pure. It checks the room id and the event ids, and builds the request:

| Action | Request |
| --- | --- |
| `Message` | a message of type `m.text` with the body |
| `MessageFormatted` | a message of type `m.text` with the plain body and the HTML body |
| `Reply` | a message of type `m.text` with the body and the relation `m.in_reply_to` to the event |
| `React` | a reaction with an annotation of the event and the emoji |
| `Redact` | a redaction of the event, with the reason if there is one |

An id that is not valid gives an error and no request.

### The real client

```rust
pub struct MatrixConfig {
    pub homeserver_url: String,
    pub user_id: String,
    pub device_id: String,
    pub access_token: String,
    pub store_dir: PathBuf,
    pub store_passphrase: String,
    pub recovery_key: Option<String>,
}

pub struct MatrixClient { /* matrix_sdk::Client */ }

impl MatrixClient {
    pub async fn connect(config: &MatrixConfig) -> anyhow::Result<Self>;
    pub async fn run_sync(&self, inbound: mpsc::Sender<Input>) -> anyhow::Result<()>;
}
```

`MatrixConfig` has a hand-written `Debug`. It shows the homeserver URL, the user id, the device
id and the store directory, and ends with `..` (`finish_non_exhaustive`). It shows neither the
access token, the store passphrase nor the recovery key. `user_id` is the full Matrix id
(`@hera:example.org`).

The operator logs in once, by hand, with the password of the account and a device id that the
operator chooses. The login is one request with `curl`; the runbook of T16 has it. The
homeserver gives an access token. The user id, the device id and the access token go into the configuration. The bot never
has the password.

`connect` does these steps:

1. Build the SDK client with the homeserver URL and the SDK store in `store_dir`, encrypted with
   the passphrase. The SDK client tries a failed request three more times.
2. Restore the session from the user id, the device id and the access token. The call itself
   waits for no request. It starts the setup of encryption of the SDK in the background, which
   makes requests. At the first start the SDK makes the encryption keys of the device and keeps them in
   the SDK store. At each later start it finds them there, so the bot is the same device.
3. Ask the homeserver who the token belongs to. This is the check of the access token. If the
   user id or the device id of the answer differs from the configuration, `connect` returns an
   error.
4. If a recovery key is configured, wait until the SDK has finished the setup of encryption. If
   the device does not have the cross-signing keys, use the recovery key. The device then has
   the cross-signing keys and signs itself, so other users see it as verified. The use of the
   recovery key can report an error after it gave the keys, for example when the account has no
   key backup that works. So `connect` reads the cross-signing status again. If the device now has the
   cross-signing keys, `connect` logs the error at `warn` and goes on. If not, `connect` returns
   the error. After the first start that verified the device, the operator can remove the
   recovery key from the Secret.

`connect` returns the error of any step, and the bot does not start. Kubernetes then starts the
bot again, and the error repeats in the log until the operator acts. The cases:

| Case | Step that fails | What the operator does |
| --- | --- | --- |
| A wrong store passphrase | 1 | Set the right passphrase. |
| An SDK store that belongs to another device id or user id | 2 | Set the old ids again, or remove the SDK store and verify the device again. |
| An access token that the homeserver refuses, or that belongs to another user or device | 3 | Log in by hand again, with the same device id, and set the new token. |
| A wrong recovery key | 4 | Set the right key. |

`MatrixClient` implements `MatrixTransport`. `send` calls `outgoing`, looks up the room, checks
that the bot is joined to it (the SDK checks this for a message, not for a redaction or for the
members), and calls `Room::send` or `Room::redact` of the SDK under
`SEND_TIMEOUT`. `members` does the same checks and asks the SDK for the joined members of the
room, under the same limit. The runtime holds one `Arc<MatrixClient>`, for the trait and for
`run_sync`.

### The sync loop

The runtime calls `run_sync` once. `run_sync` does these steps:

1. Read the Matrix id of the bot from the SDK client, for the `own` argument of the pure
   functions.
2. Send `MatrixInput::Connected`. No sync has run yet, but `connect` reached the homeserver. So
   `run_sync` takes the link as up, and `was_up` starts as true. This input is in the channel
   before any other Matrix input.
3. Register four handlers. Three are for messages, reactions and redactions. Each of these reads
   the clock, calls its pure function and sends the input, if there is one. The fourth is for an
   encrypted event that the SDK could not decrypt. If the event is current, it writes a log line
   at `warn` with the room and the event id. It sends no input.
4. Run the sync loop of the SDK. The SDK calls a function, the callback, after each sync. The
   handlers run while the SDK processes a sync, so the inputs of a sync come before the callback
   of that sync. The callback first calls `link_input` with the result of the sync and sends the
   input, if there is one. After the first sync that works, it logs the ids of the joined rooms
   once, at `info`, so an operator can see that a room is missing from the list. Then, if the
   sync failed, it does one of two things:
   * If the homeserver refuses the access token, it stops the sync loop, and `run_sync` returns
     the error. The process then ends. Kubernetes starts the bot again, and each start fails in
     `connect` until the operator sets a new token.
   * For another error, it logs the error at `warn` and waits `SYNC_RETRY` (5 seconds).

The log lines have the style of `socket.rs`: `tracing::warn!(%error, "…")`, with the room and the
event id as fields where the text names them.

`run_sync` returns only with an error. To stop the sync, the runtime drops the future of
`run_sync`.

The SDK store holds the position of the sync, so the first sync after a start delivers what the
bot missed. The age rule decides what becomes input.

A handler waits when the inbound channel is full, and the sync then waits too. No input is lost
while the runtime reads the channel. When the channel is closed, `run_sync`, the handlers and
the callback drop the input and report no error. The runtime closes the channel only when it
stops.

### The fake

```rust
#[derive(Debug, Default)]
pub struct FakeMatrix { /* Mutex over: sent: Vec<MatrixAction>, members: BTreeMap<String, Vec<String>>, failing: bool */ }

impl FakeMatrix {
    pub fn sent(&self) -> Vec<MatrixAction>;
    pub fn set_members(&self, room: &str, members: &[&str]);
    pub fn set_failing(&self, failing: bool);
}
```

It implements `MatrixTransport`. `send` adds the action to the list and succeeds. `members`
gives what the test set, or an empty list. While the fake is set to fail, both return an error
and `send` records nothing. T12 needs the failing fake to test its rule: the runtime logs a
failed send and does not stop. The fake has no way to make a call wait; T12 adds one if its tests need it.

The fake does not check ids, so it accepts an action with an id that is not valid. `MatrixClient`
refuses such an action. The fake gives an
empty list for a room that the test did not set, where `MatrixClient` returns an error. Like
`MemStore`, it is public and not behind `cfg(test)`, so the tests of T12 and T14 can use it. The
plan puts it "under `#[cfg(test)]` or a `testkit` module"; a test of another crate could not use
it under `cfg(test)`. The lock uses
the helper `locked` of `store.rs`.

## Alternatives Considered

### Alternative A: Keep `joined_rooms` in the trait, as in the plan

* **Pros**: The runtime could compare the configured rooms with the rooms the bot is in.
* **Cons**: A method with no caller, and the fake must answer it.
* **Reason for Rejection**: Nothing in the plan of T12 calls it. T12 can add `joined_rooms`
  together with the code that calls it.

### Alternative B: The password in the configuration, and a login at each start

The plan logs in with the password. An earlier version of this design added a fixed device id
to that login, and logged in at each start.

* **Pros**: No manual login. When the homeserver refuses a token, the next start gets a new one.
* **Cons**: The password of the account is in the configuration for as long as the bot runs.
* **Reason for Rejection**: The maintainer does not want the password in the configuration
  (2027-01-01).

### Alternative C: Log in once and keep the access token in a file

The bot would log in with the password and a fixed device id at the first start, and write the
access token to a file next to the SDK store.

* **Pros**: The bot needs the password for the first start only.
* **Cons**: The bot still gets the password once. The bot writes a secret to the volume.
* **Reason for Rejection**: With the access token in the configuration, the operator writes it
  and the bot writes nothing.

### Alternative D: Drop all events from before the start

An earlier version of this design did this, with one sync before the handlers are registered.

* **Pros**: No clock and no time stamp.
* **Cons**: It is a rule about the start only. After a network fault of an hour, the bot still
  runs an hour of old commands. And a restart of three seconds loses a command.
* **Reason for Rejection**: The age rule covers both cases with one pure function.

### Alternative E: Tests of the real path against a mock homeserver

The SDK has test helpers that run a mock HTTP server on the loopback interface.

* **Pros**: `connect`, the sync loop and `send` would have tests in CI.
* **Cons**: It is a real socket, against the project rule. The responses of the mock must follow
  the homeserver API by hand. The mock does not do encryption.
* **Reason for Rejection**: The pure functions hold the rules that a plugin can see. T16 tests
  the rest against a real homeserver.

### Alternative F: All message types as input

* **Pros**: A plugin could react to images or notices.
* **Cons**: Other bots send notices. A bot that reads notices can answer another bot without
  end. `MatrixInput::Message` has a text body only.
* **Reason for Rejection**: Nothing needs it yet.

### Alternative G: A crate `hera-matrix`, or a cargo feature around `matrix.rs`

* **Pros**: A build of the router, and the proofs of T15 with the model checker Kani, would not
  compile the SDK.
* **Cons**: The runtime is in `hera-core` and needs `MatrixClient`, so a separate crate needs a
  third crate for the binary. A feature adds a second build to check in CI.
* **Reason for Rejection**: Not needed until a proof tool fails on the SDK. `traits.rs` and the
  fake name no SDK type, so a feature around `pub mod matrix;` is one line later. T11 adds a note
  with this check under the heading "Task 15" of the plan.

### Alternative H: A send queue inside `MatrixClient`

`send` would only check the action and put it in a queue. A tokio task of `MatrixClient` would
send.

* **Pros**: The runtime never waits for the homeserver.
* **Cons**: No test would run the queue and its tokio task, and the caller would no longer learn
  that a send failed.
* **Reason for Rejection**: The runtime can do the same outside the real path, where a test can
  run it with `FakeMatrix`. T12 decides.

## Risks & Mitigations

* **The real path has no automated test.** CI compiles `connect`, `run_sync`, and the calls of
  the SDK in `send` and `members`, and does not run them. No test checks these rules of the real
  path:
  * the order of the steps of `connect`, and the comparison of the ids;
  * when the recovery key is used;
  * that `Connected` is sent before the handlers are registered;
  * that the four handlers are registered and read the clock;
  * that a refused token stops the sync loop and another error makes it wait;
  * that a closed channel gives no error;
  * the time limit and the check of the room in `send` and `members`.

  *Mitigation*: the rules with branches that a plugin can see are in the pure functions. The
  author compiled the calls in a prototype against the pinned version, and ran the device part
  once (see "Versions"). T16 has the manual test; T11 adds its steps to the plan under Task 16
  (file 13 of the Detailed Implementation Plan).
* **A large dependency.** `Cargo.lock` grows from 63 to 414 packages, and each package is code
  from outside. *Mitigation*: accepted; the plan chose the SDK for end-to-end encryption, which
  is not safe to write again. CI caches the build. Dependabot (`.github/dependabot.yml`) proposes
  new versions. Whether Kani can build `hera-core` with the SDK is not known; see Alternative G.
* **The SDK changes.** Its API differs from release to release. *Mitigation*: the version is
  held to 0.21.x. All use of the SDK is in `matrix.rs`; no other file names one of its types.
* **The move of `rusqlite`.** From 0.32 to 0.43, with a newer SQLite inside. *Mitigation*: the
  tests of the property store run against the new version in this task. T9 (the property store)
  tried its queries with both versions.
* **Secrets on the volume.** The SDK store holds the encryption keys of the device.
  *Mitigation*: the SDK store is encrypted with the passphrase, which is in the Kubernetes Secret
  and not on the volume. The passphrase cannot change later without a new SDK store. (Added on 2027-01-01: this is a
  limit of the bot, not of the store format. The SDK wraps a random store key with the
  passphrase and keeps it under the key `cipher` of each database file. A tool can wrap it
  again while the bot is stopped; `ROADMAP.md` has it as an idea.)
* **The clock.** The age rule compares the clock of the host with the time stamp of a homeserver.
  A host clock that is more than two minutes wrong drops every event. *Mitigation*: the nodes
  use NTP. The first command of the manual test gets no answer when the clock is wrong.
* **The homeserver refuses the access token.** An administrator, or a "log out all devices",
  makes the homeserver refuse the token. The sync loop then stops and the process ends.
  Kubernetes starts the bot again, and each start fails in `connect`. *Mitigation*: the log
  names the cause. The operator logs in by hand again with the same device id. The device and
  its encryption keys stay the same. The operator then sets the new token. A homeserver that
  gives tokens with an end date needs this work at each end date. Synapse sets no end date by
  default. See Future Improvements.
* **Two bots with one token.** They would share one device and break its encryption state.
  *Mitigation*: one deployment with one replica (T16).
* **The homeserver limits the rate of requests.** Under load it refuses a send, and `send`
  returns the error. *Mitigation*: T16 decides on an exception from the rate limit for the bot.
* **A sync that fails for ever.** An account that is locked, or a damaged SDK store, makes each
  sync fail. The process stays alive, and the plugins get one `DISCONNECT`. *Mitigation*: the
  log has one `warn` line for each failed sync. T11 adds a note under Task 16: decide on a
  liveness check.
* **A send makes the caller wait.** `send` returns when the homeserver answered, or after
  `SEND_TIMEOUT`. *Mitigation*: the rule for the runtime in "The trait".
* **A message that is decrypted late is lost.** When the keys of a message come after the
  message, the handler for messages does not run for it. The user gets no answer and sends the
  command again. *Mitigation*: accepted; the log line names the event.
* **A command during a long stop or a long network fault is lost.** A command that is older
  than two minutes when the bot gets it has no answer. See "The state of the link" for the
  network fault. *Mitigation*: accepted.
* **Rollout and rollback.** Nothing uses the transport until T12. The only change for code that
  exists is the version of `rusqlite`.

## Additional Resources

* [Implementation plan](../superpowers/plans/2026-06-26-hera-core.md), headings "Task 11", "Task
  12", "Task 15" and "Task 16".
* [Property store design](property-store.md), for the version of SQLite.
* [Plugin socket design](plugin-socket.md), for the inbound channel.
* [CLAUDE.md](../../CLAUDE.md): the standing rules for each change.

## Future Improvements

* **Accept invitations** to the rooms of the configuration.
* **Refresh tokens**, for a homeserver that gives access tokens with an end date.
* **More message types**, when a plugin needs one.
* **A reply in a thread**: `MatrixAction::Reply` gets a thread root.
* **Remove the quoted text** from the body of a reply.
* **Tell the user** when the bot cannot decrypt a message, for example with a reaction. It needs
  a new variant of `MatrixInput` and a rule in the router.

--------------------------------------------------------------------------------

## Detailed Implementation Plan

The lint rules of the workspace deny `unwrap`, `expect`, `panic!`, `todo!` and `unimplemented!`.
Each new test module carries `#[allow(clippy::unwrap_used)]`. `lib.rs` has
`#![deny(missing_docs)]`: each public item gets a `///` doc comment.

Work in these phases. Phases 1 to 6 and 8 each end with a build that passes and a commit. In
phases 3 to 5 only the tests use the new private functions and constants, so clippy reports dead
code for those commits. That is expected, and it ends in phase 6. Do not add `pub` or an `allow`
for it. No file under `.github/` changes, and the crate gets no cargo feature.

1. Files 1 to 3: the new versions. Check: `cargo test --all --all-features` passes; the tests of
   the property store are the check of the new `rusqlite`. The job `kani` of the pull request
   must stay green with the new lock file. If it does not, stop and leave a note: the workflow
   files are not to be changed in a task.
2. File 4: the trait, and the fake cases with a fake whose `send` records nothing, whose
   `members` gives an empty list, and whose setters do nothing. All three fake cases fail. Then
   write the fake.
3. File 5, inbound, with `pub mod matrix;` in file 6: the inbound cases first, with an
   `is_current` that gives `true` and three functions that give `None`. The cases that expect an
   input fail, and case 9. Then write the functions.
4. File 5, the link: the link cases first, with a `link_input` that gives `None`. Cases 1 and 2
   fail. Then write it.
5. File 5, outbound: the outbound cases first, with an `outgoing` that gives an error. All but
   case 6 fail. Then write it.
6. File 5, `MatrixConfig` with config case 1, first with `#[derive(Debug)]`: the case fails. Then
   write `Debug` by hand. Then `MatrixClient`, `connect`, `run_sync` and the trait
   implementation. No test runs the last four. Check: `cargo build --all --all-features` and
   `cargo test --all --all-features`.
7. The check of the tests from the Verification Plan.
8. Files 7 to 13. Check: the lint commands of the Verification Plan.
9. A review of the whole change against this design and the project rules.

The title of the pull request is `feat(core): Matrix transport on matrix-sdk`.

### Target Files to Create/Modify

#### 1. `Cargo.toml` (Modify)

* **Scope**: `[workspace.dependencies]`.
* **Proposed Changes**: `rusqlite = { version = "0.43", features = ["bundled"] }`, and a new line
  `matrix-sdk = { version = "0.21", default-features = false, features = ["e2e-encryption", "sqlite", "rustls-aws-lc-rs"] }`.

#### 2. `crates/hera-core/Cargo.toml` (Modify)

* **Scope**: the dependencies of the crate.
* **Proposed Changes**: `matrix-sdk.workspace = true`.

#### 3. `Cargo.lock` (Modify)

* **Scope**: the whole file.
* **Proposed Changes**: what `cargo build` writes for files 1 and 2.

#### 4. `crates/hera-core/src/traits.rs` (Modify)

* **Scope**: the effect traits.
* **Proposed Changes**: add `MatrixTransport` from the Technical Plan, with doc comments that
  state the rules of the section "The trait", and `FakeMatrix` from the section "The fake". The
  file gets a test module for the fake cases.

**Fake cases** (`#[tokio::test]`):

1. Two `send` calls: `sent()` gives the two actions in order.
2. `members` of a room that the test set gives its list; of another room, an empty list.
3. While the fake is set to fail, `send` and `members` return an error and `sent()` stays empty.
   After `set_failing(false)`, one `send` succeeds and `sent()` holds that one action.

#### 5. `crates/hera-core/src/matrix.rs` (Create)

* **Scope**: the transport.
* **Proposed Changes**: in this order: the constants `MAX_AGE`, `SEND_TIMEOUT` (30 seconds) and
  `SYNC_RETRY` (5 seconds); `is_current` and the three inbound functions; `link_input`;
  `Outgoing` and `outgoing`; `MatrixConfig`; `MatrixClient`; the tests.

The tests build an event of the SDK from JSON with `serde_json::from_value`, so they need no
homeserver. The id of the bot in the tests is `@hera:hs`, the other sender is `@a:hs`, the room
is `!r:hs`, the event is `$e1:hs` and a target event is `$t1:hs`. Each event has the time stamp
`1_000_000`, and `now_ms` is `1_000_000` unless the case says another value. A message fixture
has the fields `type`, `event_id`, `sender`, `origin_server_ts` and `content`. The lint rules
deny `panic!` in tests too, so a test takes a value out of an enum with `assert!(matches!(…))`,
as `router.rs` does, or with a helper of the test module that gives an `Option`.

**Inbound cases** (plain `#[test]`):

1. A text message from `@a:hs` gives `Message` with the room, the sender, the body and the event
   id, and `None` for `formatted_html` and `thread_root`.
2. A text message with an HTML body in a thread gives both fields.
3. A text message from `@hera:hs` gives `None`.
4. A message of type `m.notice`, and one of type `m.image`, give `None`.
5. A message with the relation `m.replace` gives `None`. The fixture has `m.new_content` too;
   the SDK refuses an edit without it.
6. A reaction gives `Reaction` with the target and the key. One from the bot gives `None`.
7. A redaction with the target at the top of the event gives `Redaction`. One with the target in
   the content gives the same. One from the bot gives `None`.
8. With `now_ms` = `1_000_000 + 120_000`, a message, a reaction and a redaction each give an
   input. With one millisecond more, each gives `None`.
9. `is_current(1_000_000, 1_000_000 + 120_000)` is true. With one millisecond more in the event,
   it is false. `is_current(0, u64::MAX)` and `is_current(u64::MAX, 0)` are false and do not
   overflow.
10. A text message with a formatted body whose format is not HTML gives `Message` with `None`
    for `formatted_html`.
11. A text message with the relation `m.in_reply_to` gives `Message`, with `None` for
    `thread_root`.

The rule "neither place has the id" of a redaction: try such an event in a test. If the SDK
refuses to read it, the branch has no case, and a comment in the code says so.

**Link cases** (plain `#[test]`):

1. Down and a sync that worked give `Connected`.
2. Up and a sync that failed give `Disconnected`.
3. Up and worked, and down and failed, give `None`.

**Outbound cases** (plain `#[test]`). Cases 1 to 4 compare the whole JSON of the content with
the expected JSON, so a field that the design does not name, such as a mention, fails the case.

1. `Message` gives `{"msgtype":"m.text","body":…}`.
2. `MessageFormatted` gives the plain body, the format `org.matrix.custom.html` and the HTML
   body.
3. `Reply` gives the body and `m.relates_to` with `m.in_reply_to` and the event id.
4. `React` gives `m.relates_to` with `rel_type` `m.annotation`, the event id and the key.
5. `Redact` gives `Outgoing::Redaction` with the target and `Some(reason)`; without a reason,
   `None`.
6. Each of the five actions with the room `room` gives an error (`is_err()`). `Reply`, `React`
   and `Redact` with the room `!r:hs` and the event `event` give an error.

**Config cases** (plain `#[test]`):

1. A `MatrixConfig` with the access token `tok-SECRET`, the passphrase `pass-SECRET` and the
   recovery key `Some("key-SECRET")`: its `Debug` text does not contain `SECRET`, and contains
   the user id.

#### 6. `crates/hera-core/src/lib.rs` (Modify)

* **Scope**: the module list.
* **Proposed Changes**: add `pub mod matrix;` with a doc comment.

#### 7. `crates/hera-core/src/README.md` (Modify)

* **Scope**: all sections.
* **Proposed Changes**: the Overview names `matrix.rs`, links this design in its list of
  designs, and says that only the runtime is not in the directory yet. Interface gets `MatrixTransport`, `MatrixConfig`, `MatrixClient` and
  `FakeMatrix`. Invariants gets the rules of the sections "Inbound: from an event to an input",
  "The state of the link" and "Outbound: from an action to a request", and that `matrix.rs` is
  the only file that names a type of the SDK. Its paragraph "Known limits" gets: a message that
  is decrypted late, a command during a long stop or network fault, the quoted text of a reply,
  and a reply in a thread. Side Effects gets the network, the clock and the store directory. Verification says
  which functions no test runs.

#### 8. `crates/hera-core/README.md` (Modify)

* **Scope**: the sentence "For now it holds …" and the list of the contents of `src`.
* **Proposed Changes**: add the Matrix transport to both.

#### 9. `crates/README.md` (Modify)

* **Scope**: the sentence that describes `hera-core`.
* **Proposed Changes**: add the Matrix transport.

#### 10. `README.md` (Modify)

* **Scope**: the sentence "The runtime and the Matrix transport are not written yet", and Global
  Side Effects.
* **Proposed Changes**: only the runtime is not written yet. Global Side Effects gets the
  network and the store directory.

#### 11. `CHANGELOG.md` (Modify)

* **Scope**: Unreleased, Added.
* **Proposed Changes**: the Matrix transport, with the rules that an operator sees: the bot
  ignores its own events, events that are not current, edits, and all that is not plain text; it
  uses an access token and a device id from the configuration, and never the password.

#### 12. `ROADMAP.md` (Modify)

* **Scope**: the line of T11.
* **Proposed Changes**: tick it.

#### 13. `docs/superpowers/plans/2026-06-26-hera-core.md` (Modify)

* **Scope**: notes under four headings.
* **Proposed Changes**:
  * Under "Task 11": this design replaces the shape in the plan, with a link. The status line of
    this design changes to "Accepted" in the same pull request.
  * Under "Task 12": the configuration fills `MatrixConfig`. It differs from the `Config` of the
    plan: a user id, a device id and an access token replace the user name and the password; a
    store passphrase and a recovery key are new; `store_path` is `store_dir`. `run_sync` takes
    `&self`, not `self`, and returns only with an error; the process then ends. The trait has no
    `joined_rooms`. `send` and `members` can take 30 seconds, so the main loop must not wait for
    them, and the order of the sends of one plugin must stay. `FakeMatrix` can fail, for the
    tests of the error paths; it cannot wait. One `Arc<MatrixClient>` serves the trait and
    `run_sync`. To stop the sync, drop the future of `run_sync`.
  * Under "Task 15": check that Kani builds `hera-core` with the SDK. If not, put `matrix.rs`
    behind a feature.
  * Under "Task 16": the build stage of the image needs a C compiler, and perhaps `cmake`, for
    the TLS library. The runbook gets the manual login: one `POST /_matrix/client/v3/login` with
    the password, a device id and the device name `hera`. The Secret gets the access token, the
    store passphrase and the recovery key; the plan's password goes out. The operator joins the
    bot to its rooms and sets up cross-signing with another Matrix client, and logs that client
    out afterwards. Decide on a liveness check, and on an exception from the rate limit of the
    homeserver for the bot. The steps of the manual test: start and see the joined rooms in the
    log; send a command in an encrypted room and get the answer; restart twice, and check that
    the account has the device of the configuration and no other, that it still shows as
    verified, and that the log of the second start has no error of the recovery key; send a
    command during a short restart and get the answer; stop for three minutes, send a command,
    start, and get no answer; cut the network for five minutes and see the plugin events
    `DISCONNECT` and `CONNECT`, once each.

### Verification Plan

* **Compilation/Build**: `cargo build --all --all-features`
* **Unit Tests**: `cargo test --all --all-features`.
* **E2E/Integration**: none in this task. The manual test is T16.
* **Check of the tests**: Do this once, by hand. Eleven changes, each undone before the next.
  Commit before the first one.
  1. Remove the check of the sender from `message_input`. Inbound case 3 must fail.
  2. Remove the check of the message type. Inbound case 4 must fail.
  3. Remove the check for an edit. Inbound case 5 must fail.
  4. Remove the age rule from `reaction_input`. Inbound case 8 must fail.
  5. Make `is_current` accept each time stamp after `now_ms`. Inbound case 9 must fail.
  6. In `outgoing`, build a `Reply` without its relation. Outbound case 3 must fail.
  7. Make `link_input` give `Connected` for each sync that worked. Link case 3 must fail.
  8. Make `link_input` give `Disconnected` for each sync that failed. Link case 3 must fail.
  9. Remove the check of the sender from `reaction_input`. Inbound case 6 must fail.
  10. Remove the check of the sender from `redaction_input`. Inbound case 7 must fail.
  11. Show the access token in the `Debug` of `MatrixConfig`. Config case 1 must fail.
* **Static Analysis & Linting**: `cargo fmt --all -- --check`,
  `cargo clippy --all-targets --all-features -- -D warnings`,
  `RUSTDOCFLAGS="-D rustdoc::broken_intra_doc_links" cargo doc --no-deps --all-features`,
  `npx --yes markdownlint-cli@0.50.1 '**/*.md' --ignore target`
* **Formal verification**: None for T11. It changes neither the codec nor the router.

--------------------------------------------------------------------------------

Drafted with EGM.
