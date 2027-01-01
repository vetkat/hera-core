# Protocol hardening (issues #23, #24, #31, #32)

* **Author:** Vetkat, drafted by Claude
* **Status:** In Review
* **Date:** 2027-01-01

--------------------------------------------------------------------------------

## Overview

Hera is a chat bot for Matrix. Its core is one process. Plugins are separate processes that
connect to the core over TCP and speak the wire protocol: frames of the form
`[size in decimal]{json}`. Three parts of the core handle a plugin. The codec (`hera-proto`)
finds and builds frames. The socket (`socket.rs`) reads and writes them. The router (`router.rs`)
is a pure function, `decide`, that takes the router state and one input and returns actions.

While the directory READMEs and the socket were written, four issues collected limits that the
code does not check. This design decides each point of the four issues: fix it, or accept it
with a reason. The maintainer asked for this before the work on the next tasks goes on.

The issues:

* [#23](https://github.com/vetkat/hera-core/issues/23): the codec
* [#24](https://github.com/vetkat/hera-core/issues/24): the router, at `hello` and for rooms
* [#31](https://github.com/vetkat/hera-core/issues/31): the socket, for a peer without the token
* [#32](https://github.com/vetkat/hera-core/issues/32): the router, after it asked for a close

Issue #25 is about a release script. It changes no contract and needs no design.

### Terms

* **Token**: the shared secret that a plugin gives in its first request, `hello`.
* **Authenticated**: a connection whose `hello` the router accepted.
* **Plugin id**: the name that a plugin gives in `hello`. It is the first part of each property
  key of the plugin, so it separates the stored data of the plugins.
* **The runtime**: the part of the core that will perform the actions of the router (T12, not
  written yet).

## The Problem

Each issue lists its points. In short:

1. The codec can build a frame that it refuses to read, and it never refuses a peer that sends
   only digits.
2. The router lets two connections use one plugin id, answers a `hello` for a connection that it
   does not know, does not use its list of rooms, and reads each message as a command when the
   command prefix is empty.
3. The socket has no limit on the number of connections, on the wait for the first frame, or on
   the size of the first frame.
4. The router keeps a connection in its state after it asked the socket to close it. Requests
   that the socket had read before the close still reach the router, which handles them.

## Goals

* Each point of the four issues has a decision in this document.
* Each fix has a test that failed first.
* The README of each changed directory lists what is still not checked.

## Non-Goals

* **A limit in bytes for the outbound queue of a connection.** Accepted, see decision S4.
* **Proofs of the router.** T15.
* **Protection against a peer that has the token.** Such a peer is a plugin, and the core trusts
  its plugins. The limits of the socket are for a peer without the token.

## Open Questions

* **The allow-list of rooms (decision R4) changes what an empty list means.** Today an empty
  `RouterState::rooms` has no effect. After R4 a bot with an empty list reacts to no room. The
  maintainer can ask for the other reading: an empty list allows every room.

## Critical User Journeys (CUJs)

### CUJ 1: A plugin restarts while its old connection is still open

* **Given**: the plugin `ping` is connected and authenticated. Its process dies, and the core
  has not yet seen the end of the old connection.
* **When**: the new process connects and sends a correct `hello` with the id `ping`.
* **Then**: the new connection is authenticated. The router asks the socket to close the old
  one, and forgets it.
* **Covered by**: router case 1.

### CUJ 2: A peer without the token

* **Given**: a peer that can reach the port and does not have the token.
* **When**: it opens a connection and sends nothing; or sends the start of a frame of 1 MiB; or
  opens connections without end.
* **Then**: the socket ends a connection that gives no complete first request in 10 seconds, or
  whose first frame is larger than 4096 bytes. The socket refuses new connections while 64 are
  open.
* **Covered by**: socket cases 1 to 4.

### CUJ 3: A wrong `hello` and a correct one that arrive together

* **Given**: a peer sends two `hello` requests in one packet. The first has a wrong token.
* **When**: the router gets both requests.
* **Then**: the router asks for a close at the first. It returns no action for the second, and
  no connection is authenticated.
* **Covered by**: router cases 2 and 3.

### CUJ 4: A message in a room that is not in the list

* **Given**: the account of the bot is joined to the room `!other:hs`, which is not in
  `RouterState::rooms`.
* **When**: a user sends `!ping` there, and a plugin asks the core to send a message there.
* **Then**: no plugin gets the message or the command. The plugin gets a failure response.
* **Covered by**: router cases 5 and 6.

### Tests outside the CUJs

Codec cases 1 to 5, router cases 4 and 7, and socket case 5.

## Technical Plan (Architecture)

The decisions have a letter for the part (C codec, R router, S socket) and a number.

### The codec (#23)

**C1. `encode_frame` checks what it builds.** Its result becomes
`Result<Vec<u8>, FrameError>`. It returns `FrameError::Unexpected(byte)` when the text does not
start with `{` (with the first byte, or `0` for an empty text), and `FrameError::Oversize` when
the text is longer than `MAX_FRAME`. So each frame that it builds, `frame_bounds` reads.
`encode_response` and `encode_event` already return a `Result`; they pass the error on. Their
error type is `serde_json::Error` today. It becomes a new enum `EncodeError` with the variants
`Json` and `Frame`.

**C2. A stream of digits is refused.** `MAX_FRAME` has 7 digits. `frame_bounds` returns
`FrameError::Oversize` when it has read more than 7 digits, also when no `{` has arrived. A size
with leading zeros that is longer than 7 digits is refused too; `encode_frame` never writes one.

**C3. A size below 2 is refused.** The smallest JSON object is `{}`. `frame_bounds` returns a
new error, `FrameError::Undersize`, for the sizes 0 and 1. Before, the size 0 gave an empty
payload, and the size 1 gave the payload `{`.

**C4. Proofs.** The Kani harnesses of `frame_bounds` are updated for C1 to C3, and two are new:
each size of 0 or 1 gives `Undersize`, and 8 digits give `Oversize`. `decode_frame` gets one
harness for "never panics" over 6 bytes. No harness covers `message.rs`: it is `serde_json` on
text, which is too large for the model checker. Its unit tests stay the check. This is recorded
in `docs/verification.md`.

These are changes to the public API of `hera-proto`. The project is before 1.0.0, so they are
allowed in a minor version, and `CHANGELOG.md` names them under Changed.

### The router (#24 and #32)

**R1. One connection for each plugin id; the new one wins.** When a correct `hello` names a
plugin id that another connection has, the router returns `CloseConnection` for the older
connection, removes it from the state, and accepts the new one. The other choice, to refuse the
new one, would lock a plugin out after a crash until the core sees the end of the old
connection, and the socket has no time limit for a silent connection that is authenticated.

**R2. The router forgets a connection when it asks for its close (#32).** `decide` has one place
for this: after it has the list of actions, it removes each connection that a `CloseConnection`
in the list names. So no path can forget it.

**R3. A request for a connection that is not in the state gives no action.** Such a request
comes from a connection that is being closed, or from a fault of the runtime. Before, a correct
`hello` got a success response, and any other request got a `CloseConnection`. With R2 and R3,
nothing of a connection is handled after the router asked for its close.

**R4. `RouterState::rooms` is an allow-list.** A message, a reaction or a redaction in a room
that is not in the list gives no action. A request `message`, `reply`, `react`, `redact` or
`members` for such a room gets a failure response with the error `room not allowed`, and no
Matrix action. `Connected` and `Disconnected` are not about a room and do not change. The
Matrix transport (T11) gives the router the events of every room that the account is joined to,
so this check is the only one.

**R5. An empty command prefix turns commands off.** With an empty `command_prefix`, no message
is a command. `MESSAGE` events still go to the subscribers.

**R6. A second `hello` on an authenticated connection stays as it is.** It gets the failure
response `unknown request`, and the connection stays open. `hello` is valid once. A test now
fixes this, and the README states it as a rule.

### The socket (#31)

**S1. At most 64 connections.** `MAX_CONNECTIONS` = 64. When the table of connections holds 64,
the accept loop drops a new connection at once and logs at `warn`. The router hears nothing of
it. A bot has a handful of plugins.

**S2. The first request must come in 10 seconds.** `HELLO_TIMEOUT` = 10 seconds. A connection
that has not given one complete request in that time ends, with the cause `NoHello`. After the
first request there is no time limit: a plugin can be silent for days.

**S3. The first frame is at most 4096 bytes.** `MAX_FIRST_FRAME` = 4096. While a connection has
given no request, the reader ends it when its buffer holds more than 4096 bytes and no complete
frame. A `hello` is a token, a plugin id and a version. The socket cannot know if the connection
is authenticated, so the rule is about the first frame and not about the token.

**S4. The outbound queue stays bounded in frames.** Accepted. The frames come from the router,
for plugins that are authenticated. A bound in bytes would need a counter that the sender and
the writer share. The deployment (T16) puts the port on a network that only plugins reach.

### The order of the work

Three pull requests against `dev`, in this order: the router (closes #24 and #32), the codec
(closes #23), the socket (closes #31). The socket uses `encode_frame` in its tests only, so the
order of the last two is free.

## Alternatives Considered

### Alternative A: The runtime skips requests of a closed connection (#32)

* **Pros**: The router does not change.
* **Cons**: A rule of the protocol would live in the runtime, outside the pure function and its
  tests.
* **Reason for Rejection**: R2 is two lines in `decide`.

### Alternative B: Refuse the new connection when a plugin id is in use

* **Pros**: A second plugin with a wrong id cannot push the first one out.
* **Cons**: After a crash, the plugin cannot come back until the core sees the old connection
  end. That can take hours.
* **Reason for Rejection**: Two plugins with one id are a fault of the configuration, which the
  operator sees in the log of both. A plugin that cannot come back is a fault at run time.

### Alternative C: Keep `encode_frame` without a `Result`, and check in its callers

* **Pros**: The public function does not change.
* **Cons**: Each new caller must remember the check.
* **Reason for Rejection**: The issue is that the encoder can build what the decoder refuses.

### Alternative D: A time limit until the connection is authenticated, not until the first frame

* **Pros**: It also ends a peer that sends a valid first frame slowly after a wrong one.
* **Cons**: The socket would need to know the state of the router.
* **Reason for Rejection**: The router closes a connection at a first request that is not a
  correct `hello`, so the first request decides.

## Risks & Mitigations

* **R4 changes what a running setup does.** A bot whose list of rooms is empty stops reacting.
  *Mitigation*: nothing runs yet; the runtime (T12) fills the list from the configuration. See
  Open Questions.
* **R1 lets two plugins with one id push each other out without end.** *Mitigation*: the socket
  logs each connection and each end, with the cause `Closed`.
* **C1 and C3 change the public API of `hera-proto`.** *Mitigation*: no plugin SDK exists yet
  (T13). `CHANGELOG.md` names the changes.
* **S1 lets a peer without the token fill all 64 places.** Each place is free again after 10
  seconds (S2), but a peer that keeps opening connections can keep real plugins out.
  *Mitigation*: the deployment puts the port on a network that only plugins reach. Accepted.
* **The Kani harnesses cannot be run on the development machine.** Kani is not installed there.
  *Mitigation*: the job `kani` of the pull request runs them, and the pull request is not merged
  while it fails.

## Additional Resources

* The four issues, linked in the Overview.
* [Plugin socket design](plugin-socket.md), for the limits that exist.
* [CLAUDE.md](../../CLAUDE.md): the standing rules.
* [docs/versioning.md](../versioning.md): what counts as a contract.

## Future Improvements

* **A bound in bytes** for the outbound queue.
* **A time limit for a silent connection** that is authenticated, with a ping of the protocol.

--------------------------------------------------------------------------------

## Detailed Implementation Plan

The lint rules deny `unwrap`, `expect`, `panic!`, `todo!` and `unimplemented!`; test modules
allow `unwrap` only. Each case is written first and seen to fail. Each pull request updates the
README of its directory, `CHANGELOG.md`, and the Known limits list.

### Target Files to Create/Modify

#### 1. `crates/hera-core/src/router.rs` (Modify), pull request 1

* **Scope**: `decide`, `decide_request`, `decide_hello`, `decide_authed_request`,
  `decide_matrix`.
* **Proposed Changes**: R1 to R6.

**Router cases:**

1. Connection 1 is authenticated as `ping`. A correct `hello` with `ping` on connection 2 gives
   `CloseConnection(1)` and a success response to 2. The state has connection 2 only.
2. A `hello` with a wrong token gives `CloseConnection`, and the connection is no longer in the
   state. The same for a first request that is not `hello`.
3. After case 2, a correct `hello` for the same connection gives no action, and the state has no
   connection. A request `rooms` for a connection that was never connected gives no action.
4. A second `hello` on an authenticated connection gives the failure response
   `unknown request`, and the connection stays authenticated.
5. With `rooms` = {`!r:hs`}: a message, a reaction and a redaction in `!other:hs` give no
   action, also when a plugin is subscribed and has a command that fits. The same events in
   `!r:hs` give their actions.
6. With `rooms` = {`!r:hs`}: each of `message`, `reply`, `react`, `redact` and `members` for
   `!other:hs` gives one failure response with `room not allowed`, and no other action.
7. With an empty command prefix, the message `ping` gives the `MESSAGE` event to a subscriber
   and no command to a plugin that registered `ping`.

The tests that exist use the rooms `!r:hs`, `!a:hs` and `!b:hs`. Their state helper gets these
three rooms.

#### 2. `crates/hera-proto/src/frame.rs`, `message.rs` (Modify), pull request 2

* **Scope**: `encode_frame`, `frame_bounds`, `FrameError`, `encode_response`, `encode_event`,
  the Kani harnesses.
* **Proposed Changes**: C1 to C4. The callers in `router.rs` and the tests of `socket.rs` follow
  the new types.

**Codec cases:**

1. `encode_frame("{}")` gives `2{}`. `encode_frame("[]")` gives `Unexpected(b'[')`.
   `encode_frame("")` gives `Unexpected(0)`.
2. `encode_frame` of a text of `MAX_FRAME` bytes that starts with `{` succeeds, and
   `frame_bounds` reads the result. One byte more gives `Oversize`.
3. `frame_bounds` of `1048576` (7 digits, no `{`) gives `Ok(None)`. Of `10485760` (8 digits) it
   gives `Oversize`. Of `00000001` it gives `Oversize`.
4. `frame_bounds` of `0{` and of `1{` gives `Undersize`. Of `2{}` it gives the payload `{}`.
5. `encode_response` of a response whose JSON is longer than `MAX_FRAME` gives
   `EncodeError::Frame(Oversize)`.

#### 3. `crates/hera-core/src/socket.rs` (Modify), pull request 3

* **Scope**: the constants, `FrameReader`, `Cause`, `accept_loop`, `exchange`.
* **Proposed Changes**: S1 to S3.

**Socket cases** (in-memory streams, paused clock):

1. A connection that sends nothing ends after 10 seconds of virtual time, with
   `PluginDisconnected`. At 9 seconds it is still open.
2. A connection that sent one request and then nothing is still open after one hour.
3. A first frame with the declared size 4097 and as many bytes ends the connection, and the
   runtime gets no request. A first frame of 4096 bytes gives its request. A second frame of
   5000 bytes gives its request too.
4. With 64 connections open, connection 65 is closed: its client reads the end of the stream,
   and the runtime gets no `PluginConnected` for it. After one of the 64 ends, a new connection
   is accepted.
5. The reader cases that exist still pass: the rule of 32 bytes with no `{` stays.

#### 4. The READMEs, `CHANGELOG.md`, `docs/verification.md`, `docs/designs/plugin-socket.md`

* **Scope**: the Known limits lists of `crates/hera-core/src/README.md` and
  `crates/hera-proto/src/README.md`; Unreleased in `CHANGELOG.md`; the list of harnesses.
* **Proposed Changes**: each pull request removes the limits that it fixes, states the new
  rules under Invariants, and adds its entries to `CHANGELOG.md`. The socket design gets one
  line that points to this document for the three new limits.

### Verification Plan

* **Compilation/Build**: `cargo build --all --all-features`
* **Unit Tests**: `cargo test --all --all-features`
* **Check of the tests**: once for each pull request, by hand, each change undone before the
  next. Commit first.
  * Router: remove the step of R2; case 2 must fail. Accept a `hello` for an unknown connection;
    case 3 must fail. Remove the room check from `decide_matrix`; case 5 must fail.
  * Codec: remove the digit limit; case 3 must fail. Remove the check of `{` from
    `encode_frame`; case 1 must fail.
  * Socket: remove the time limit; case 1 must fail. Apply the size limit to each frame; case 3
    must fail. Remove the connection limit; case 4 must fail.
* **Static Analysis & Linting**: `cargo fmt --all -- --check`,
  `cargo clippy --all-targets --all-features -- -D warnings`,
  `RUSTDOCFLAGS="-D rustdoc::broken_intra_doc_links" cargo doc --no-deps --all-features`,
  `npx --yes markdownlint-cli@0.50.1 '**/*.md' --ignore target`
* **Formal verification**: the job `kani` of each pull request. Pull request 2 changes the
  harnesses.

--------------------------------------------------------------------------------

Drafted with EGM.
