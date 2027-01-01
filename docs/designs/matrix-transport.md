# Matrix transport (T11)

* **Author:** Vetkat, drafted by Claude
* **Status:** In Review
* **Date:** 2027-01-01

--------------------------------------------------------------------------------

## Overview

Hera is a chat bot for Matrix. It has a core, which is one process, and plugins, which are
separate processes. The part of the core that decides what to do is the router. The router is
pure: its function `decide` takes one `Input` value and returns a list of `Action` values. A
second part, the runtime (T12), will perform the actions through three effect traits. Two exist:
`PropertyStore` and `PluginSocket`. This design adds the third, `MatrixTransport`, and the code
behind it.

The transport has two directions. Inbound: it turns what happens in Matrix rooms (a message, a
reaction, a redaction) into `Input::Matrix` values for the runtime. Outbound: it performs a
`MatrixAction` of the router (send a message, a reply, a reaction, a redaction) and answers the
question "who is in this room". The real implementation uses the crate `matrix-sdk`, which does
the Matrix protocol and end-to-end encryption. A fake implementation records what it is asked to
do, for the tests of the runtime.

This is T11 of the [implementation plan](../superpowers/plans/2026-06-26-hera-core.md) (heading
"Task 11") and [issue #4](https://github.com/vetkat/hera-core/issues/4). The runtime is T12. The
deployment and the manual test against a real homeserver are T16.

## The Problem

The plan gives the trait and says that the body follows the current `matrix-sdk`. It leaves these
points open.

1. **The version of the SDK and of SQLite.** Cargo allows one crate that links SQLite in a build.
   The property store pins `rusqlite` 0.32. The current `matrix-sdk` is 0.21.0, and its store,
   `matrix-sdk-sqlite` 0.21.0, requires `rusqlite` 0.43 (crates.io, 2027-01-01).
2. **What a bot must not react to.** The SDK delivers every event of every room: the messages of
   the bot itself, messages that were sent while the bot was down, and edits of old messages. A
   bot that feeds all of these to its plugins answers itself, runs old commands after a restart
   or after a network fault, and runs a command again when its sender corrects a typing error.
3. **The device.** A plain login with a password makes a new device each time. An encrypted room
   trusts a device, not an account, so the bot must be the same device after each restart.
4. **Tests.** The project rule says that tests never use the real network. No homeserver exists
   in CI. So the code that talks to a homeserver cannot be tested here, and as much as possible
   must be outside that code.

## Goals

* The trait `MatrixTransport`, which the runtime uses, and a fake that records calls.
* A real client that keeps its device over restarts, reads and sends in encrypted
  rooms, and gives the runtime `Input::Matrix` values.
* The rules of what becomes an input, and of how an action becomes a Matrix event, are pure
  functions with tests.
* The bot never gets its own events as input, and never gets an event that is more than two
  minutes old.
* `cargo build` and the tests pass with one version of SQLite for both stores.

## Non-Goals

* **The runtime and the configuration from the environment.** T12. This design defines the
  values that the client needs, as a struct; T12 fills it.
* **A test against a homeserver.** The manual test of T16 accepts the real path. See Risks.
* **Joining rooms.** The operator invites the bot and accepts the invitation by hand, or with a
  tool, before the first start. The bot does not accept invitations.
* **Setting up cross-signing and the recovery key.** The runbook of T16 does that once, by hand.
  The client only uses a recovery key that exists.
* **Message kinds other than plain text.** Images, files, notices, emotes and edits give no
  input.
* **A send queue that survives a restart.** A send that fails is reported to the caller and is
  not tried again.
* **A reply in a thread.** `MatrixAction::Reply` has no thread, so a reply to a message in a
  thread goes to the main timeline of the room. See Future Improvements.
* **A crate of its own for the transport.** See Alternative F.

## Open Questions

* **The password stays in the configuration.** The bot logs in at each start (see "The real
  client"), so it needs the password each time. The other choice is an access token in the
  configuration, made once by hand (Alternative B). The maintainer decides; this design follows
  the plan.
* **Two minutes.** The age limit of an input is a constant, `MAX_AGE`. A longer limit runs more
  old commands after a fault; a shorter one loses more commands during a restart.

## Critical User Journeys (CUJs)

### CUJ 1: A user sends a command in an encrypted room

* **Given**: the bot runs and is a member of the room.
* **When**: a user sends the text `!ping`.
* **Then**: the runtime gets `Input::Matrix(MatrixInput::Message { … })` with the room, the
  sender, the body and the event id.
* **Covered by**: inbound cases 1 and 2. That the SDK decrypts the event is covered by the manual
  test of T16 only.

### CUJ 2: A plugin answers

* **Given**: the router returned `MatrixAction::Reply { room, in_reply_to, body }`.
* **When**: the runtime calls `send` with it.
* **Then**: the room gets a text message that is a reply to that event.
* **Covered by**: outbound cases 1 to 5 for the content of the event. That the event reaches the
  room is covered by T16 only.

### CUJ 3: The bot restarts

* **Given**: the bot ran before. While it was down, a user sent one command ten minutes ago and
  one command ten seconds ago.
* **When**: the bot starts.
* **Then**: it is the same device as before, so it can read the room. The runtime gets
  `MatrixInput::Connected` and the newer command, not the older one.
* **Covered by**: inbound case 8 for the age rule, link cases 1 to 3 for `Connected`. That the
  device is the same is covered by T16 only.

### CUJ 4: The bot does not answer itself

* **Given**: a plugin that repeats each message.
* **When**: the bot sends a message to the room, and the homeserver delivers it back to the bot.
* **Then**: the runtime gets no input for it.
* **Covered by**: inbound case 3.

### CUJ 5: A test of the runtime

* **Given**: a test of T12 with a `FakeMatrix`.
* **When**: the runtime performs `Action::Matrix(a)` and `Action::MembersQuery`.
* **Then**: the fake holds `a` in its list, and gives the members that the test set. A test can
  also make the fake fail.
* **Covered by**: fake cases 1 to 3.

## Technical Plan (Architecture)

```mermaid
flowchart LR
    HS[homeserver] -- sync --> SDK[matrix-sdk Client]
    SDK -- events --> T[translation, pure]
    T -- Input::Matrix --> R[runtime, T12]
    R -- "send, members" --> M[MatrixClient]
    M -- content, pure --> SDK
    SDK -- requests --> HS
```

The new module `matrix.rs` has three parts: the pure functions (events to inputs, actions to
event contents, the state of the link), and the real client `MatrixClient`. The trait and the
fake `FakeMatrix` are in `traits.rs`, which names no type of the SDK.

### The trait

```rust
#[async_trait]
pub trait MatrixTransport: Send + Sync {
    async fn send(&self, action: MatrixAction) -> anyhow::Result<()>;
    async fn members(&self, room: &str) -> anyhow::Result<Vec<String>>;
}
```

* `send` performs one action. An error means that the homeserver did not accept the event, or
  that the action names a room or an event id that is not valid, or a room that the bot is not
  in. The caller logs it; it is never fatal.
* `members` gives the Matrix ids of the users who are joined to the room, in no fixed order. It
  can ask the homeserver, so it can take time and can fail.

The plan also has `joined_rooms`. No action of the router needs it: the router answers the
request `rooms` from its own state. So the trait does not have it.

### Versions

* `matrix-sdk` = `0.21` (any 0.21.x; `Cargo.lock` holds the exact version, 0.21.0), with `default-features = false` and the features `e2e-encryption`,
  `sqlite` and `rustls-aws-lc-rs`. The last one selects a TLS library that is built from C source,
  so the image needs no OpenSSL, and the build stage needs a C compiler.
* `rusqlite` moves from `0.32` to `0.43`, still with `bundled`. The property store uses only
  `open`, `execute`, `prepare` and `query`; its tests run unchanged.
* `Cargo.lock` grows from 63 to 414 packages. See Risks.

The calls that this design names were compiled against these versions in a prototype, with the
Rust version of the workspace (1.101).

### Inbound: from an event to an input

Three pure functions, one for each kind of event. Each takes the id of the room, the Matrix id of
the bot, the time now in milliseconds since 1970, and the event of the SDK. Each gives
`Option<MatrixInput>`:

```rust
const MAX_AGE: Duration = Duration::from_secs(120);

fn message_input(room: &str, own: &str, now_ms: u64, event: &OriginalSyncRoomMessageEvent) -> Option<MatrixInput>;
fn reaction_input(room: &str, own: &str, now_ms: u64, event: &OriginalSyncReactionEvent) -> Option<MatrixInput>;
fn redaction_input(room: &str, own: &str, now_ms: u64, event: &OriginalSyncRoomRedactionEvent) -> Option<MatrixInput>;
```

The rules:

* An event whose sender is the bot gives `None`.
* An event whose time stamp (`origin_server_ts`) is more than `MAX_AGE` before `now_ms` gives
  `None`. This is the rule against old commands. It holds after a restart and after a network
  fault alike, because in both cases the SDK delivers what the bot missed. The homeserver of the
  sender sets the time stamp. A homeserver that sets a false one gains nothing: it can as well
  send the command now.
* A message gives an input only when its type is `m.text`. The body and the event id are copied.
  `formatted_html` is the formatted body when the format is HTML. `thread_root` is the root event
  when the message is in a thread.
* A message that replaces another one (an edit) gives `None`.
* A reaction gives its target event and its key.
* A redaction gives the event that it redacts. The id can be in one of two places of the event,
  by the version of the room; the function looks in both. If neither has it, the result is `None`.

The functions do not read the clock. The handler reads it and passes the value.

### The state of the link

```rust
fn link_input(was_up: bool, sync_ok: bool) -> Option<MatrixInput>;
```

The router sends `Connected` and `Disconnected` on to the plugins, so each must come once for
each change. `link_input` gives `Connected` when the link was down and a sync worked,
`Disconnected` when the link was up and a sync failed, and `None` in the two other cases. The
link starts down.

### Outbound: from an action to a content

```rust
enum Outgoing {
    Message(RoomMessageEventContent),
    Reaction(ReactionEventContent),
    Redaction { target: OwnedEventId, reason: Option<String> },
}

fn outgoing(action: &MatrixAction) -> anyhow::Result<(OwnedRoomId, Outgoing)>;
```

`outgoing` is pure. It checks the room id and the event ids, and builds the content:

| Action | Content |
| --- | --- |
| `Message` | `m.text` with the body |
| `MessageFormatted` | `m.text` with the plain body and the HTML body |
| `Reply` | `m.text` with the body and the relation `m.in_reply_to` to the event |
| `React` | `m.reaction` with an annotation of the event and the emoji |
| `Redact` | a redaction of the event, with the reason if there is one |

An id that is not valid gives an error and no request.

### The real client

```rust
pub struct MatrixConfig {
    pub homeserver_url: String,
    pub user: String,
    pub password: String,
    pub device_id: String,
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

`MatrixConfig` has a hand-written `Debug` that shows no password, passphrase or key.

`connect` does these steps:

1. Build the SDK client with the homeserver URL and a SQLite store in `store_dir`, encrypted
   with the passphrase. The store holds the room state, the position of the sync and the
   encryption keys of the device.
2. Log in with the user name, the password and the device id of the configuration, with the
   device name `hera`. The bot logs in at each start. A login with the id of a device that exists
   gives a new access token for that same device, and the store holds its keys, so the bot is the
   same device after each restart. No access token is kept on disk.
3. If a recovery key is configured: wait until the SDK has finished its start of the encryption,
   and if recovery is not enabled on this device, use the key. That gives the device the
   cross-signing keys, so other users see it as verified.

An error in any step is returned, and the bot does not start. This includes a wrong password, a
wrong recovery key, and a store that belongs to another device id. For the last one the operator
sets the old device id again, or removes the store and verifies the new device (runbook of T16).

`MatrixClient` implements `MatrixTransport`. `send` calls `outgoing`, looks up the room, and
calls `Room::send` or `Room::redact` of the SDK. `members` asks the SDK for the joined members
of the room. T12 holds one `Arc<MatrixClient>`, for the trait and for `run_sync`.

### The sync loop

`run_sync` is called once. It does these steps:

1. Register four handlers: for messages, reactions and redactions, each reads the clock, calls
   its pure function and sends the input; for an encrypted event that the SDK could not decrypt,
   a log line at `warn` with the room and the event id, and no input.
2. Sync in a loop, with the loop of the SDK that calls a function after each sync. That function
   does four things in this order:
   * If the inbound channel is closed, it stops the loop, and `run_sync` returns `Ok`.
   * It calls `link_input` with the result of the sync and sends the input, if there is one.
     After the first sync that works, it logs the ids of the joined rooms once, at `info`, so an
     operator can see a room that the bot is not in.
   * If the sync failed because the homeserver does not know the access token, it stops the
     loop, and `run_sync` returns the error. The process then ends, and the next start logs in
     again.
   * If the sync failed for another reason, it waits 5 seconds. The SDK itself tries a request
     again a few times before it reports the fault.

The first sync after a start delivers what the bot missed. The age rule of "Inbound" decides what
becomes input.

A handler waits when the inbound channel is full; the sync then waits too. So the runtime must
not wait for `send` or `members` in the loop that reads the inbound channel: a slow homeserver
would then stop all plugins. T12 gives the Matrix actions to one task that performs them in
order; it can test that with the fake. This task writes that under Task 12.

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

It implements `MatrixTransport`: `send` adds the action to the list and succeeds; `members` gives
what the test set, or an empty list. While it is set to fail, both give an error and `send`
records nothing. The fake does not check ids, so it accepts an action that the real client
refuses. It is public and not behind `cfg(test)`, as `MemStore` is, so T12 and T14 can use it.
The lock uses the helper `locked` of `store.rs`.

## Alternatives Considered

### Alternative A: Keep `joined_rooms` in the trait, as in the plan

* **Pros**: The runtime could compare the configured rooms with the rooms the bot is in.
* **Cons**: A method with no caller, and the fake must answer it.
* **Reason for Rejection**: Nothing in the plan of T12 calls it. T12 can add it with its use.

### Alternative B: An access token and a device id in the configuration

* **Pros**: No password in the bot, and no session file.
* **Cons**: The operator must make the token by hand, and again when the homeserver ends it.
* **Reason for Rejection**: The plan has a user name and a password. See Open Questions.

### Alternative B2: Log in once and keep the session in a file

The first draft did this: a file `session.json` with the access token next to the store.

* **Pros**: One login for the life of the device.
* **Cons**: Two places hold the identity of the device, and they can disagree: a stop between the
  login and the write of the file gives a new device at the next start, which the store refuses.
  An access token lies on the volume. A token that the homeserver ended needs work by hand.
* **Reason for Rejection**: A login at each start with a fixed device id has none of these
  faults, and less code.

### Alternative C: Drop all events from before the start

The first draft did this, with one sync before the handlers are registered.

* **Pros**: No clock and no time stamp.
* **Cons**: It is a rule about the start only. After a network fault of an hour, the bot still
  runs an hour of old commands. And a restart of three seconds loses a command.
* **Reason for Rejection**: The age rule covers both cases with one pure function.

### Alternative D: Tests of the real client against a mock homeserver

The SDK has test helpers that run a mock HTTP server on the loopback interface.

* **Pros**: Login, sync and send would have tests in CI.
* **Cons**: It is a real socket, against the project rule, and the mock answers must follow the
  homeserver API by hand. Encryption cannot be faked this way with little work.
* **Reason for Rejection**: The pure functions hold the rules of this design. What is left is
  calls of the SDK, and T16 tests those against a real homeserver.

### Alternative E: All message kinds as input

* **Pros**: A plugin could react to images or notices.
* **Cons**: Other bots send notices; a bot that reads notices can answer another bot for ever.
  `MatrixInput::Message` has a text body only.
* **Reason for Rejection**: Nothing needs it yet.

### Alternative F: A crate `hera-matrix`, or a cargo feature around `matrix.rs`

* **Pros**: A build of the router, and the proofs of T15, would not compile the SDK.
* **Cons**: The runtime of T12 is in `hera-core` and needs the client, so a separate crate needs
  a third crate for the binary. A feature adds a second build to check in CI.
* **Reason for Rejection**: Not needed until a proof tool fails on the SDK. `traits.rs` and the
  fake name no SDK type, so a feature around `pub mod matrix;` is one line later. This task
  writes the check under Task 15.

### Alternative G: A send queue inside `MatrixClient`

`send` would only check the action and put it in a queue; a task of the client would send.

* **Pros**: The runtime never waits for the homeserver.
* **Cons**: The queue and its task would be code that no test runs, and the caller no longer
  learns that a send failed.
* **Reason for Rejection**: The same queue in the runtime (T12) can be tested with the fake.

## Risks & Mitigations

* **The real path has no automated test.** `connect`, `run_sync`, and the calls of the SDK in
  `send` and `members` are compiled and not run in CI. They hold these rules, which no test
  checks: the order of the steps of `connect`; when the recovery key is used; that the four
  handlers are registered and read the clock; that an unknown token ends the loop and another
  fault waits 5 seconds; that a closed channel ends the loop. *Mitigation*: the rules with
  branches that a plugin can see are in the pure functions. The calls were compiled in a
  prototype against the pinned version. T16 has the manual test; this task adds its steps to the
  plan under Task 16 (see file 10).
* **A large dependency.** `Cargo.lock` grows from 63 to 414 packages. A clean build takes
  minutes, and each package is code from outside. *Mitigation*: accepted; the plan chose the SDK
  for end-to-end encryption, which is not safe to write again. CI caches the build. Dependabot
  reports known faults. Whether Kani can build `hera-core` with the SDK is not known; see
  Alternative F.
* **The SDK changes.** Its API differs from release to release. *Mitigation*: the version is
  pinned to `0.21`. All use of the SDK is in `matrix.rs`; no other file names one of its types.
* **The move of `rusqlite`.** From 0.32 to 0.43, with a newer SQLite inside. *Mitigation*: the
  tests of the property store run against the new version in this task. The queries were tried
  with both versions in T9.
* **Secrets on the volume.** The store holds the encryption keys of the device. *Mitigation*:
  the store is encrypted with the passphrase, which is in the secret of the deployment and not
  on the volume. The passphrase cannot change later without a new store.
* **The clock.** The age rule compares the clock of the host with the time stamp of a homeserver.
  A host clock that is more than two minutes ahead drops every event. *Mitigation*: the nodes
  use NTP. The manual test shows the fault at once.
* **A fixed device id.** Two bots with the same account and device id would end each other's
  token. *Mitigation*: one deployment with one replica (T16).
* **A send makes the runtime wait.** `send` returns when the homeserver answered. *Mitigation*:
  the rule for T12 in "The sync loop".
* **A command during a long stop is lost.** One that is older than two minutes at the start gets
  no answer. *Mitigation*: accepted.
* **Rollout and rollback.** Nothing uses the transport until T12. The only change for code that
  exists is the version of `rusqlite`.

## Additional Resources

* [Implementation plan](../superpowers/plans/2026-06-26-hera-core.md), headings "Task 11", "Task
  12" and "Task 16".
* [Property store design](property-store.md), for the version of SQLite.
* [Plugin socket design](plugin-socket.md), for the inbound channel.
* [CLAUDE.md](../../CLAUDE.md): the standing rules for each change.

## Future Improvements

* **Accept invitations** to the rooms of the configuration.
* **More message kinds**, when a plugin needs one.
* **A reply in a thread**: `MatrixAction::Reply` gets a thread root.
* **Tell the user** when the bot cannot decrypt a message, for example with a reaction. It needs
  a new variant of `MatrixInput` and a rule in the router.

--------------------------------------------------------------------------------

## Detailed Implementation Plan

The lint rules of the workspace deny `unwrap`, `expect`, `panic!`, `todo!` and `unimplemented!`.
The test module of `matrix.rs` carries `#[allow(clippy::unwrap_used)]`. `lib.rs` has
`#![deny(missing_docs)]`: each public item gets a `///` doc comment.

Work in these phases. Each ends with a build that passes and a commit.

1. Files 1 and 2: the new versions. Check: `cargo test --all --all-features` passes; the tests of
   the property store are the check of the new `rusqlite`.
2. File 3: the trait, and the fake cases with a fake whose `send` records nothing. Fake cases 1
   and 3 fail. Then write the fake.
3. File 4, inbound, with `pub mod matrix;` in file 5: the inbound cases first, with three
   functions that give `None`. The cases that expect an input fail. Then write the functions.
4. File 4, the link: the link cases first, with a `link_input` that gives `None`. Cases 1 and 2
   fail. Then write it.
5. File 4, outbound: the outbound cases first, with an `outgoing` that gives an error. All but
   case 6 fail. Then write it.
6. File 4, `MatrixConfig` with its case, `MatrixClient`, `connect`, `run_sync` and the trait
   implementation. No test runs the last four. Check: `cargo build --all --all-features`.
7. The check of the tests from the Verification Plan.
8. Files 5 to 10. Check: the lint commands of the Verification Plan.
9. A review of the whole change against this design and the project rules.

The title of the pull request is `feat(core): Matrix transport on matrix-sdk`.

### Target Files to Create/Modify

#### 1. `Cargo.toml` (Modify)

* **Scope**: `[workspace.dependencies]`.
* **Proposed Changes**: `rusqlite = { version = "0.43", features = ["bundled"] }`, and a new line
  `matrix-sdk = { version = "0.21", default-features = false, features = ["e2e-encryption", "sqlite", "rustls-aws-lc-rs"] }`.

#### 2. `crates/hera-core/Cargo.toml` and `Cargo.lock` (Modify)

* **Scope**: the dependencies of the crate.
* **Proposed Changes**: `matrix-sdk.workspace = true`. `Cargo.lock` changes with it.

#### 3. `crates/hera-core/src/traits.rs` (Modify)

* **Scope**: the effect traits.
* **Proposed Changes**: add `MatrixTransport` from the Technical Plan, with doc comments that
  state the rules of the section "The trait", and `FakeMatrix` from the section "The fake". The
  file gets a test module, with `#[allow(clippy::unwrap_used)]`, for the fake cases.

**Fake cases** (`#[tokio::test]`):

1. Two `send` calls: `sent()` gives the two actions in order.
2. `members` of a room that the test set gives its list; of another room, an empty list.
3. While the fake is set to fail, `send` and `members` give an error and `sent()` stays empty.
   After `set_failing(false)`, `send` works again.

#### 4. `crates/hera-core/src/matrix.rs` (Create)

* **Scope**: the transport.
* **Proposed Changes**: in this order: `MAX_AGE` and the three inbound functions; `link_input`;
  `Outgoing` and `outgoing`; `MatrixConfig`; `MatrixClient`; the tests. The constant for the wait
  after a failed sync is `SYNC_RETRY`, 5 seconds.

The tests build an event of the SDK from JSON with `serde_json::from_value`, so they need no
homeserver. The id of the bot in the tests is `@hera:hs`. Each event has the time stamp
`1_000_000`, and `now_ms` is `1_000_000` unless the case says another value.

**Inbound cases:**

1. A text message from `@a:hs` gives `Message` with the room, the sender, the body and the event
   id, and `None` for `formatted_html` and `thread_root`.
2. A text message with an HTML body in a thread gives both fields.
3. A text message from `@hera:hs` gives `None`.
4. A message of type `m.notice`, and one of type `m.image`, give `None`.
5. A message with the relation `m.replace` gives `None`.
6. A reaction gives `Reaction` with the target and the key. One from the bot gives `None`.
7. A redaction with the target at the top of the event gives `Redaction`. One with the target in
   the content gives the same. One from the bot gives `None`.
8. With `now_ms` = `1_000_000 + 120_000`, a message, a reaction and a redaction each give an
   input. With one millisecond more, each gives `None`. With `now_ms` = `0` (an event from the
   future), each gives an input.

**Link cases:**

1. Down and a sync that worked give `Connected`.
2. Up and a sync that failed give `Disconnected`.
3. Up and worked, and down and failed, give `None`.

**Outbound cases.** Each compares the JSON of the content with the expected JSON.

1. `Message` gives `{"msgtype":"m.text","body":…}`.
2. `MessageFormatted` gives the plain body, the format `org.matrix.custom.html` and the HTML
   body.
3. `Reply` gives the body and `m.relates_to` with `m.in_reply_to` and the event id.
4. `React` gives `m.relates_to` with `rel_type` `m.annotation`, the event id and the key.
5. `Redact` gives the target and the reason; without a reason, `None`.
6. A room id that is not valid, and an event id that is not valid, give an error.

**One more case**: the `Debug` text of a `MatrixConfig` does not contain its password, its
passphrase or its recovery key.

#### 5. `crates/hera-core/src/lib.rs` (Modify)

* **Scope**: the module list.
* **Proposed Changes**: add `pub mod matrix;` with a doc comment.

#### 6. `crates/hera-core/src/README.md` (Modify)

* **Scope**: all five sections.
* **Proposed Changes**: the Overview names `matrix.rs` and says that only the runtime is not in
  the directory yet. Interface gets `MatrixTransport`, `MatrixConfig`, `MatrixClient` and
  `FakeMatrix`. Invariants gets the rules of "Inbound", "The state of the link" and "Outbound",
  and that `matrix.rs` is the only file that names a type of the SDK. Known limits gets the
  accepted risks. Side Effects gets the network, the clock and the store directory. Verification
  says which functions no test runs.

#### 7. `crates/hera-core/README.md`, `crates/README.md`, `README.md` (Modify)

* **Scope**: the sentences that list the parts that exist, and the sentence "The runtime and the
  Matrix transport are not written yet" of the root README.
* **Proposed Changes**: the transport exists; the list of what is not written starts at T12. The
  root README gets the network and the store directory under Global Side Effects.

#### 8. `CHANGELOG.md` (Modify)

* **Scope**: Unreleased, Added.
* **Proposed Changes**: the Matrix transport, with the rules that an operator sees: the bot
  ignores its own events, events that are more than two minutes old, edits, and all that is not
  plain text; it logs in at each start with a fixed device id.

#### 9. `ROADMAP.md` (Modify)

* **Scope**: the line of T11.
* **Proposed Changes**: tick it.

#### 10. `docs/superpowers/plans/2026-06-26-hera-core.md` (Modify)

* **Scope**: notes under four headings.
* **Proposed Changes**:
  * Under "Task 11": this design replaces the shape in the plan, with a link.
  * Under "Task 12": the configuration fills `MatrixConfig`, with a device id and a store
    passphrase that the plan does not have. The trait has no `joined_rooms`. The loop must not
    wait for `send` or `members`; one task performs the Matrix actions in order. `FakeMatrix` can
    fail, for the tests of the error paths. One `Arc<MatrixClient>` serves the trait and
    `run_sync`; when `run_sync` returns an error, the process ends.
  * Under "Task 15": check that Kani builds `hera-core` with the SDK. If not, put `matrix.rs`
    behind a feature.
  * Under "Task 16": the build stage of the image needs a C compiler and `cmake` for the TLS
    library. The secret gets the device id and the store passphrase. The operator joins the bot
    to its rooms before the first start. The steps of the manual test: start and see the joined
    rooms in the log; send a command in an encrypted room and get the answer; restart and check
    that the device id is the same and the device still shows as verified; send a command during
    a short restart and get the answer; stop for three minutes, send a command, start, and get no
    answer; cut the network for a minute and see one `DISCONNECT` and one `CONNECT` at a plugin.

### Verification Plan

* **Compilation/Build**: `cargo build --all --all-features`
* **Unit Tests**: `cargo test --all --all-features`.
* **E2E/Integration**: none in this task. The manual test is T16.
* **Check of the tests**: Do this once, by hand. Six changes, each undone before the next.
  Commit before the first one.
  1. Remove the check of the sender from `message_input`. Inbound case 3 must fail.
  2. Remove the check of the message type. Inbound case 4 must fail.
  3. Remove the check for a replacement. Inbound case 5 must fail.
  4. Remove the check of the age from `reaction_input`. Inbound case 8 must fail.
  5. In `outgoing`, build a `Reply` without its relation. Outbound case 3 must fail.
  6. Make `link_input` give `Connected` for each sync that worked. Link case 3 must fail.
* **Static Analysis & Linting**: `cargo fmt --all -- --check`,
  `cargo clippy --all-targets --all-features -- -D warnings`,
  `RUSTDOCFLAGS="-D rustdoc::broken_intra_doc_links" cargo doc --no-deps --all-features`,
  `npx --yes markdownlint-cli@0.50.1 '**/*.md' --ignore target`
* **Formal verification**: None for T11. It changes neither the codec nor the router.

--------------------------------------------------------------------------------

Drafted with EGM.
