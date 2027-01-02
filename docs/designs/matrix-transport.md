# Matrix transport (T11)

* **Author:** Vetkat, drafted by Claude
* **Status:** Accepted
* **Date:** 2027-01-01

--------------------------------------------------------------------------------

## Overview

Hera is a chat bot for Matrix. It has a core, which is one process, and plugins, which are
separate processes. The part of the core that decides what to do is the router. The router is
pure: its function `decide` takes the router state and one `Input` value, and returns a list of
`Action` values.

A second part, the runtime, will run the actions through three effect traits. Two exist:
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
the router.

T16 is the deployment and the manual test against a real homeserver. The bot runs as one
container in Kubernetes, which starts it again when the process ends. The data of the bot is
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
2. **What a bot must not react to.** The SDK delivers every event of every room. That includes
   the messages of the bot itself, messages that users sent while the bot did not run, and
   edits of old messages.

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
* **The join of rooms.** The operator invites the bot. The operator then accepts the invitation for
  the account of the bot, with another Matrix client, before the first start. The bot does not
  accept invitations.
* **The setup of cross-signing and of the recovery key.** The runbook of T16 does that once, by hand.
  `MatrixClient` only uses a recovery key that exists.
* **Message types other than `m.text`.** Images, files, notices and emotes give no input. An
  edit gives no input.
* **A send queue that survives a restart.** `send` returns an error to the caller and does not
  try again.
* **A reply in a thread.** `MatrixAction::Reply` has no thread, so a reply to a message in a
  thread goes to the main timeline of the room. See Future Improvements.
* **The removal of the quoted text from a reply.** Some clients put the text of the old message,
  in lines that start with `>`, before the body of a reply. The body goes to the router as it
  is. So the router does not see a command that a user sends as a reply from such a client.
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

* **Given**: the bot ran before. While it did not run, a user sent one command ten minutes ago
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

* `send` runs one action. It returns an error in four cases:
  * The action names a room id or an event id that is not valid.
  * The bot is not a member of the room.
  * The homeserver refuses the event.
  * The homeserver does not answer in `SEND_TIMEOUT` (30 seconds). After this error the result
    is not known: the event can still reach the room.

  The caller logs the error. The error does not stop the bot. `SEND_TIMEOUT` is the limit for
  the whole call, with the tries of the SDK inside it.
* `members` gives the Matrix ids of the members of the room, in no fixed order. It can ask the
  homeserver, with the same time limit. It returns an error for a room id that is not valid,
  and for a room that the bot is not a member of.

Both calls can take up to `SEND_TIMEOUT`. A caller that must go on with other work in that time
must not wait for them in its main loop. This is a rule for the runtime, and T12 chooses how.

The plan also has `joined_rooms`. No action of the router needs it: the router answers the
plugin request `rooms` from its own state. So the trait does not have it.

### Versions

* `matrix-sdk` = `0.21`, in the form of the other dependencies of the workspace: any 0.21.x,
  with the exact version (0.21.0) in `Cargo.lock`, which is in the repository. The plan asks for
  an exact version. The lock file gives that, and Dependabot can still propose 0.21.1.

  It has
  `default-features = false` and the features `e2e-encryption`, `sqlite` and `rustls-aws-lc-rs`.
  The last one selects a TLS library that is built from C source, so the image needs no OpenSSL,
  and the build stage needs a C compiler. On some targets that library also needs `cmake`. T16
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
store. Both runs had the same device id and the same device key.

A second user sent messages to an encrypted room the whole time. The second run decrypted the
messages that the user sent between the runs, and the second user saw one device of the bot. This run is not part of the test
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

One pure function for the age rule, and one for each kind of event. Each of the three takes
four values:

* the id of the room
* the Matrix id of the bot
* the current time in milliseconds since 1970
* the event of the SDK

Each gives `Option<MatrixInput>`:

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

The SDK delivers the events of every room that the account is a member of. The transport gives
all of them to the runtime. The router does not compare the room with its list of rooms. That
is a known limit of the router.

### The state of the link

```rust
fn link_input(was_up: bool, sync_ok: bool) -> Option<MatrixInput>;
```

The router sends `Connected` and `Disconnected` on to the plugins, so each must come once for
each change. `link_input` gives `Connected` when the link was down and a sync worked. It gives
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
operator chooses. The login is one request with `curl`, and the runbook of T16 has it. The
homeserver gives an access token. The user id, the device id and the access token go into the
configuration. The bot never has the password.

`connect` does these steps:

1. Build the SDK client with the homeserver URL and the SDK store in `store_dir`, encrypted with
   the passphrase. The SDK client tries a failed request three more times.
2. Restore the session from the user id, the device id and the access token. The call itself
   waits for no request. It starts the setup of encryption of the SDK in the background, which
   makes requests. At the first start the SDK makes the encryption keys of the device and keeps
   them in the SDK store. At each later start it finds them there, so the bot is the same
   device.
3. Ask the homeserver who the token belongs to. This is the check of the access token. If the
   user id or the device id of the answer differs from the configuration, `connect` returns an
   error.
4. If the configuration has a recovery key, wait until the SDK finished the setup of
   encryption. If the device does not have the cross-signing keys, use the recovery key. The
   device then has the cross-signing keys and signs itself, so other users see it as verified.

   The use of the recovery key can report an error after it gave the keys, for example when
   the account has no key backup that works. So `connect` reads the cross-signing status
   again. If the device now has the cross-signing keys, `connect` logs the error at `warn` and
   goes on. If not, `connect` returns the error.

   After the first start that verified the device, the operator can remove the recovery key
   from the Secret.

`connect` returns the error of any step, and the bot does not start. Kubernetes then starts the
bot again, and the error repeats in the log until the operator acts. The cases:

| Case | Step that fails | What the operator does |
| --- | --- | --- |
| A wrong store passphrase | 1 | Set the right passphrase. |
| An SDK store that belongs to another device id or user id | 2 | Set the old ids again, or remove the SDK store and verify the device again. |
| An access token that the homeserver refuses, or that belongs to another user or device | 3 | Log in by hand again, with the same device id, and set the new token. |
| A wrong recovery key | 4 | Set the right key. |

`MatrixClient` implements `MatrixTransport`. `send` calls `outgoing`, looks up the room, and
checks that the bot is a member of it. (The SDK checks this for a message, and not for a
redaction or for the members.) Then it calls `Room::send` or `Room::redact` of the SDK under
`SEND_TIMEOUT`. `members` does the same checks and asks the SDK for the joined members of the
room, under the same limit. The runtime holds one `Arc<MatrixClient>`, for the trait and for
`run_sync`.

### The sync loop

The runtime calls `run_sync` once. `run_sync` does these steps:

1. Read the Matrix id of the bot from the SDK client, for the `own` argument of the pure
   functions.
2. Send `MatrixInput::Connected`. No sync ran yet, but `connect` reached the homeserver. So
   `run_sync` takes the link as up, and `was_up` starts as true. This input is in the channel
   before any other Matrix input.
3. Register four handlers. Three are for messages, reactions and redactions. Each of these reads
   the clock, calls its pure function and sends the input, if there is one. The fourth is for an
   encrypted event that the SDK could not decrypt. If the event is current, it writes a log line
   at `warn` with the room and the event id. It sends no input.
4. Run the sync loop of the SDK. The SDK calls a function, the callback, after each sync. The
   handlers run while the SDK processes a sync, so the inputs of a sync come before the callback
   of that sync.

   The callback first calls `link_input` with the result of the sync and sends the
   input, if there is one. After the first sync that works, it logs the ids of the joined rooms
   once, at `info`. So an operator can see that a room is missing from the list. Then, if the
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
while the runtime reads the channel. After the runtime closed the channel, `run_sync`, the
handlers and the callback drop the input and report no error. The runtime closes the channel only when it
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
failed send and does not stop.

The fake has no way to make a call wait. T12 adds one if its
tests need it.

The fake does not check ids, so it accepts an action with an id that is not valid. `MatrixClient`
refuses such an action. The fake gives an empty list for a room that the test did not set,
where `MatrixClient` returns an error.

Like `MemStore`, it is public and not behind
`cfg(test)`, so the tests of T12 and T14 can use it. The plan puts it "under `#[cfg(test)]` or
a `testkit` module". A test of another crate could not use it under `cfg(test)`. The lock uses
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

The bot would log in with the password and a fixed device id at the first start. It would write
the access token to a file next to the SDK store.

* **Pros**: The bot needs the password for the first start only.
* **Cons**: The bot still gets the password once. The bot writes a secret to the volume.
* **Reason for Rejection**: With the access token in the configuration, the operator writes it
  and the bot writes nothing.

### Alternative D: Drop all events from before the start

An earlier version of this design did this, with one sync before it registered the handlers.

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
  * the order of the steps of `connect`, and the comparison of the ids
  * the cases in which `connect` uses the recovery key
  * that `run_sync` sends `Connected` before it registers the handlers
  * that `run_sync` registers the four handlers, and that they read the clock
  * that a refused token stops the sync loop and another error makes it wait
  * that a closed channel gives no error
  * the time limit and the check of the room in `send` and `members`

  *Mitigation*: the rules with branches that a plugin can see are in the pure functions. The
  author compiled the calls in a prototype against the pinned version, and ran the device part
  once (see "Versions"). T16 has the manual test, and T11 adds its steps to the plan under Task 16
  (file 13 of [the plan](../superpowers/plans/2027-01-01-matrix-transport.md)).
* **A large dependency.** `Cargo.lock` grows from 63 to 414 packages, and each package is code
  from outside.

  *Mitigation*: accepted. The plan chose the SDK for end-to-end encryption, which
  is not safe to write again. CI caches the build. Dependabot (`.github/dependabot.yml`) proposes
  new versions. Nobody knows yet if Kani can build `hera-core` with the SDK. See Alternative G.
* **The SDK changes.** Its API differs from release to release. *Mitigation*: the manifest
  holds the version to 0.21.x. All use of the SDK is in `matrix.rs`, and no other file names
  one of its types.
* **The move of `rusqlite`.** From 0.32 to 0.43, with a newer SQLite inside. *Mitigation*: the
  tests of the property store run against the new version in this task. T9 (the property store)
  tried its queries with both versions.
* **Secrets on the volume.** The SDK store holds the encryption keys of the device.

  *Mitigation*: the SDK encrypts its store with the passphrase, which is in the Kubernetes
  Secret and not on the volume. The passphrase cannot change later without a new SDK store.
  (Added on 2027-01-01: this is a limit of the bot, and not of the store format. The SDK wraps
  a random store key with the passphrase and keeps it under the key `cipher` of each database
  file. A tool can wrap it again while the bot does not run. `ROADMAP.md` has it as an idea.)
* **The clock.** The age rule compares the clock of the host with the time stamp of a homeserver.
  A host clock that is more than two minutes wrong drops every event. *Mitigation*: the nodes
  use NTP. The first command of the manual test gets no answer when the clock is wrong.
* **The homeserver refuses the access token.** An administrator, or a "log out all devices",
  makes the homeserver refuse the token. The sync loop then stops and the process ends.
  Kubernetes starts the bot again, and each start fails in `connect`.

  *Mitigation*: the log
  names the cause. The operator logs in by hand again with the same device id. The device and
  its encryption keys stay the same. The operator then sets the new token.

  A homeserver that
  gives tokens with an end date needs this work at each end date. Synapse sets no end date by
  default. See Future Improvements.
* **Two bots with one token.** They would share one device and break its encryption state.
  *Mitigation*: one deployment with one replica (T16).
* **The homeserver limits the rate of requests.** Under load it refuses a send, and `send`
  returns the error. *Mitigation*: T16 decides on an exception from the rate limit for the bot.
* **A sync that fails for ever.** A locked account, or a damaged SDK store, makes each
  sync fail. The process stays alive, and the plugins get one `DISCONNECT`. *Mitigation*: the
  log has one `warn` line for each failed sync. T11 adds a note under Task 16: decide on a
  liveness check.
* **A send makes the caller wait.** `send` returns when the homeserver answered, or after
  `SEND_TIMEOUT`. *Mitigation*: the rule for the runtime in "The trait".
* **The bot loses a message that it can decrypt only late.** When the keys of a message come
  after the message, the handler for messages does not run for it. The user gets no answer and
  sends the command again. *Mitigation*: accepted, and the log line names the event.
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

The plan is in [`2027-01-01-matrix-transport.md`](../superpowers/plans/2027-01-01-matrix-transport.md).

--------------------------------------------------------------------------------

Drafted with EGM.
