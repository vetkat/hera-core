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
   bot that feeds all of these to its plugins answers itself, runs old commands after a restart,
   and runs a command again when its sender corrects a typing error.
3. **The session.** A login with a password makes a new device each time. An encrypted room
   trusts a device, not an account, so the bot must log in once and be the same device after each
   restart.
4. **Tests.** The project rule says that tests never use the real network. No homeserver exists
   in CI. So the code that talks to a homeserver cannot be tested here, and as much as possible
   must be outside that code.

## Goals

* The trait `MatrixTransport`, which the runtime uses, and a fake that records calls.
* A real client that logs in once, keeps its device over restarts, reads and sends in encrypted
  rooms, and gives the runtime `Input::Matrix` values.
* The rules of what becomes an input, and of how an action becomes a Matrix event, are pure
  functions with tests.
* The bot never gets its own events as input, and never gets events from before its start.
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

## Open Questions

* **The login.** This design takes the user name and the password from the configuration, as the
  plan does, logs in on the first start, and keeps the session in a file next to the store. The
  other choice is an access token and a device id in the configuration, made once by hand: no
  password in the bot and no session file, but one more manual step, and a token that the
  homeserver can end. The maintainer decides; the change is small (see Alternative B).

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

* **Given**: the bot ran before, and users sent three commands while it was down.
* **When**: the bot starts.
* **Then**: it is the same device as before, so it can read the room. The runtime gets
  `MatrixInput::Connected` and none of the three commands.
* **Covered by**: T16 only. The rule is in "The sync loop".

### CUJ 4: The bot does not answer itself

* **Given**: a plugin that repeats each message.
* **When**: the bot sends a message to the room, and the homeserver delivers it back to the bot.
* **Then**: the runtime gets no input for it.
* **Covered by**: inbound case 3.

### CUJ 5: A test of the runtime

* **Given**: a test of T12 with a `FakeMatrix`.
* **When**: the runtime performs `Action::Matrix(a)` and `Action::MembersQuery`.
* **Then**: the fake holds `a` in its list, and gives the members that the test set.
* **Covered by**: fake cases 1 and 2.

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

The new module `matrix.rs` has four parts: the translation of events to inputs (pure), the
translation of actions to event contents (pure), the real client `MatrixClient`, and the fake
`FakeMatrix`. The trait is in `traits.rs`.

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
* `members` gives the Matrix ids of the users who are joined to the room, in ascending order.

The plan also has `joined_rooms`. No action of the router needs it: the router answers the
request `rooms` from its own state. So the trait does not have it.

### Versions

* `matrix-sdk` = `0.21`, with `default-features = false` and the features `e2e-encryption`,
  `sqlite` and `rustls-aws-lc-rs`. The last one selects a TLS library that is built from source,
  so the image needs no OpenSSL.
* `rusqlite` moves from `0.32` to `0.43`, still with `bundled`. The property store uses only
  `open`, `execute`, `prepare` and `query`; its tests run unchanged.
* `Cargo.lock` grows from 63 to about 410 packages. See Risks.

The calls that this design names were compiled against these versions in a prototype, with the
Rust version of the workspace (1.101).

### Inbound: from an event to an input

Three pure functions, one for each kind of event. Each takes the id of the room, the Matrix id of
the bot, and the event of the SDK, and gives `Option<MatrixInput>`:

```rust
fn message_input(room: &str, own: &str, event: &OriginalSyncRoomMessageEvent) -> Option<MatrixInput>;
fn reaction_input(room: &str, own: &str, event: &OriginalSyncReactionEvent) -> Option<MatrixInput>;
fn redaction_input(room: &str, own: &str, event: &OriginalSyncRoomRedactionEvent) -> Option<MatrixInput>;
```

The rules:

* An event whose sender is the bot gives `None`.
* A message gives an input only when its type is `m.text`. The body and the event id are copied.
  `formatted_html` is the formatted body when the format is HTML. `thread_root` is the root event
  when the message is in a thread.
* A message that replaces another one (an edit) gives `None`.
* A reaction gives its target event and its key.
* A redaction gives the event that it redacts. The id can be in one of two places of the event,
  by the version of the room; the function looks in both. If neither has it, the result is `None`.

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
    pub store_dir: PathBuf,
    pub store_passphrase: Option<String>,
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
   with the passphrase if there is one. The store holds the room state and the encryption keys.
2. If the file `session.json` exists in `store_dir`, restore the session from it. If not, log in
   with the user name and the password, with the device name `hera`, and write the session to
   that file, readable by its owner only. The session is the user id, the device id and the
   access token.
3. If a recovery key is configured and recovery is not yet enabled on this device, use the key.
   That gives the device the cross-signing keys, so other users see it as verified, and the keys
   of old messages.

An error in any step is returned. The bot does not start with half a login.

`MatrixClient` implements `MatrixTransport`. `send` calls `outgoing`, looks up the room, and
calls `Room::send` or `Room::redact` of the SDK. `members` asks the SDK for the joined members
of the room.

### The sync loop

`run_sync` does these steps:

1. One sync with no handlers. This moves the position of the bot to "now", so the events from
   before the start give no input.
2. Register four handlers: for messages, reactions and redactions, each calls its pure function
   and sends the input; for an encrypted event that the SDK could not decrypt, a log line at
   `warn` with the room and the event id, and no input.
3. Send `MatrixInput::Connected`.
4. Sync in a loop. When a sync fails, send `MatrixInput::Disconnected`, wait 5 seconds and go on.
   At the next sync that works, send `MatrixInput::Connected`.

`run_sync` returns `Ok` when the inbound channel is closed, and an error only from step 1.

A handler ignores a room that the bot is not joined to. A handler waits when the inbound channel
is full; the sync then waits too.

### The fake

```rust
#[derive(Debug, Default)]
pub struct FakeMatrix { /* sent: Mutex<Vec<MatrixAction>>, members: Mutex<BTreeMap<String, Vec<String>>> */ }

impl FakeMatrix {
    pub fn sent(&self) -> Vec<MatrixAction>;
    pub fn set_members(&self, room: &str, members: &[&str]);
}
```

It implements `MatrixTransport`: `send` adds the action to the list and succeeds; `members` gives
what the test set, or an empty list. It is public and not behind `cfg(test)`, as `MemStore` is,
so T12 and T14 can use it.

## Alternatives Considered

### Alternative A: Keep `joined_rooms` in the trait, as in the plan

* **Pros**: The runtime could compare the configured rooms with the rooms the bot is in.
* **Cons**: A method with no caller, and the fake must answer it.
* **Reason for Rejection**: Nothing in the plan of T12 calls it. T12 can add it with its use.

### Alternative B: An access token and a device id in the configuration

* **Pros**: No password in the bot, and no session file.
* **Cons**: The operator must make the token by hand, and again when the homeserver ends it.
* **Reason for Rejection**: The plan has a user name and a password. See Open Questions.

### Alternative C: Give the runtime the events from before the start

* **Pros**: A command that a user sent during a restart is not lost.
* **Cons**: After a long stop the bot runs old commands, and on the first start it answers the
  history of each room.
* **Reason for Rejection**: For a chat bot, a late answer to an old command is worse than no
  answer.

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

## Risks & Mitigations

* **The real path has no automated test.** `connect`, `run_sync`, and the calls of the SDK in
  `send` and `members` are compiled and not run in CI. An error there shows at the first real
  start. *Mitigation*: those functions hold no rule of their own; they call the pure functions
  and the SDK. The calls were compiled in a prototype against the pinned version. T16 has the
  manual test; this task adds its steps to the plan under Task 16: log in, restart and check that
  the device is the same, send a command in an encrypted room, check that a command that was sent
  during the restart is not run.
* **A large dependency.** `Cargo.lock` grows from 63 to about 410 packages. A clean build takes
  minutes, and each package is code from outside. *Mitigation*: accepted; the plan chose the SDK
  for end-to-end encryption, which is not safe to write again. CI caches the build. Dependabot
  reports known faults.
* **The SDK changes.** Its API differs from release to release. *Mitigation*: the version is
  pinned to `0.21`. All use of the SDK is in `matrix.rs`; no other file names one of its types.
* **The move of `rusqlite`.** From 0.32 to 0.43, with a newer SQLite inside. *Mitigation*: the
  tests of the property store run against the new version in this task. The queries were tried
  with both versions in T9.
* **Secrets on the volume.** `session.json` holds the access token, and the store holds the
  encryption keys. *Mitigation*: the file is readable by its owner only, the volume is for the
  bot only (T16), and a passphrase for the store can be set.
* **A send makes the runtime wait.** `send` returns when the homeserver answered. A slow
  homeserver then stops the loop of T12. *Mitigation*: not solved here. T12 decides whether it
  waits or starts a task for each send; this task writes that under Task 12.
* **A command during a restart is lost.** See Alternative C. *Mitigation*: accepted.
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

--------------------------------------------------------------------------------

## Detailed Implementation Plan

The lint rules of the workspace deny `unwrap`, `expect`, `panic!`, `todo!` and `unimplemented!`.
The test module of `matrix.rs` carries `#[allow(clippy::unwrap_used)]`. `lib.rs` has
`#![deny(missing_docs)]`: each public item gets a `///` doc comment.

Work in these phases. Each ends with a build that passes and a commit.

1. Files 1 and 2: the new versions. Check: `cargo test --all --all-features` passes; the tests of
   the property store are the check of the new `rusqlite`.
2. File 3 and the fake in file 4, with `pub mod matrix;` in file 5: the fake cases first, with a
   fake whose `send` records nothing. Fake case 1 fails. Then write the fake.
3. File 4, inbound: the inbound cases first, with three functions that give `None`. The cases
   that expect an input fail. Then write the functions.
4. File 4, outbound: the outbound cases first, with an `outgoing` that gives an error. All fail.
   Then write it.
5. File 4, `MatrixConfig`, `MatrixClient`, `connect`, `run_sync` and the trait implementation.
   No test runs them. Check: `cargo build --all --all-features`.
6. The check of the tests from the Verification Plan.
7. Files 5 to 11. Check: the lint commands of the Verification Plan.
8. A review of the whole change against this design and the project rules.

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
  state the rules of the section "The trait".

#### 4. `crates/hera-core/src/matrix.rs` (Create)

* **Scope**: the transport.
* **Proposed Changes**: in this order: the three inbound functions; `Outgoing` and `outgoing`;
  `MatrixConfig`; `MatrixClient`; `FakeMatrix`; the tests.

The tests build an event of the SDK from JSON with `serde_json::from_value`, so they need no
homeserver. The id of the bot in the tests is `@hera:hs`.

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

**Outbound cases.** Each compares the JSON of the content with the expected JSON.

1. `Message` gives `{"msgtype":"m.text","body":…}`.
2. `MessageFormatted` gives the plain body, the format `org.matrix.custom.html` and the HTML
   body.
3. `Reply` gives the body and `m.relates_to` with `m.in_reply_to` and the event id.
4. `React` gives `m.relates_to` with `rel_type` `m.annotation`, the event id and the key.
5. `Redact` gives the target and the reason; without a reason, `None`.
6. A room id that is not valid, and an event id that is not valid, give an error.

**Fake cases** (`#[tokio::test]`):

1. Two `send` calls: `sent()` gives the two actions in order.
2. `members` of a room that the test set gives its list; of another room, an empty list.

**One more case**: the `Debug` text of a `MatrixConfig` does not contain its password, its
passphrase or its recovery key.

#### 5. `crates/hera-core/src/lib.rs` (Modify)

* **Scope**: the module list.
* **Proposed Changes**: add `pub mod matrix;` with a doc comment.

#### 6. `crates/hera-core/src/README.md` (Modify)

* **Scope**: all five sections.
* **Proposed Changes**: the Overview names `matrix.rs` and says that only the runtime is not in
  the directory yet. Interface gets `MatrixTransport`, `MatrixConfig`, `MatrixClient` and
  `FakeMatrix`. Invariants gets the rules of "Inbound" and "Outbound", and that `matrix.rs` is
  the only file that names a type of the SDK. Known limits gets the accepted risks. Side Effects
  gets the network, the store directory and `session.json`. Verification says which functions no
  test runs.

#### 7. `crates/hera-core/README.md`, `crates/README.md`, `README.md` (Modify)

* **Scope**: the sentences that list the parts that exist, and the sentence "The runtime and the
  Matrix transport are not written yet" of the root README.
* **Proposed Changes**: the transport exists; the list of what is not written starts at T12. The
  root README gets the network and the store directory under Global Side Effects.

#### 8. `CHANGELOG.md` (Modify)

* **Scope**: Unreleased, Added.
* **Proposed Changes**: the Matrix transport, with the rules that an operator sees: the bot
  ignores its own events, events from before its start, edits, and all that is not plain text.

#### 9. `ROADMAP.md` (Modify)

* **Scope**: the line of T11.
* **Proposed Changes**: tick it.

#### 10. `docs/superpowers/plans/2026-06-26-hera-core.md` (Modify)

* **Scope**: notes under three headings.
* **Proposed Changes**:
  * Under "Task 11": this design replaces the shape in the plan, with a link.
  * Under "Task 12": the configuration fills `MatrixConfig`. The trait has no `joined_rooms`.
    `send` waits for the homeserver; decide whether the loop waits.
  * Under "Task 16": the steps of the manual test from Risks, and that the operator joins the bot
    to its rooms before the first start.

#### 11. `docs/versioning.md` (Modify, if needed)

* **Scope**: the list of contracts.
* **Proposed Changes**: none, unless the list names the dependencies. Check.

### Verification Plan

* **Compilation/Build**: `cargo build --all --all-features`
* **Unit Tests**: `cargo test --all --all-features`.
* **E2E/Integration**: none in this task. The manual test is T16.
* **Check of the tests**: Do this once, by hand. Four changes, each undone before the next.
  1. Remove the check of the sender from `message_input`. Inbound case 3 must fail.
  2. Remove the check of the message type. Inbound case 4 must fail.
  3. Remove the check for a replacement. Inbound case 5 must fail.
  4. In `outgoing`, build a `Reply` without its relation. Outbound case 3 must fail.
* **Static Analysis & Linting**: `cargo fmt --all -- --check`,
  `cargo clippy --all-targets --all-features -- -D warnings`,
  `RUSTDOCFLAGS="-D rustdoc::broken_intra_doc_links" cargo doc --no-deps --all-features`,
  `npx --yes markdownlint-cli@0.50.1 '**/*.md' --ignore target`
* **Formal verification**: None for T11. It changes neither the codec nor the router.

--------------------------------------------------------------------------------

Drafted with EGM.
