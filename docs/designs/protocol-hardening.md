# Protocol hardening (issues #23, #24, #31, #32)

* **Author:** Vetkat, drafted by Claude
* **Status:** Accepted
* **Date:** 2027-01-01

--------------------------------------------------------------------------------

## Overview

Hera is a chat bot for Matrix. Its core is one process. Plugins are separate processes that
connect to the core over TCP and speak the wire protocol: frames of the form
`[size in decimal]{json}`.

Three parts of the core handle a plugin. The codec (`hera-proto`)
finds and builds frames. The socket (`socket.rs`) reads and writes them. The router (`router.rs`)
is a pure function, `decide`, that takes the router state and one input and returns actions.

During the work on the directory READMEs and the socket, four issues collected limits that the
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
* **The runtime**: the part of the core that will run the actions of the router (T12, not
  written yet).

## The Problem

Each issue lists its points. In short:

1. The codec can build a frame that it refuses to read, and it never refuses a peer that sends
   only digits.
2. The router lets two connections use one plugin id. It answers a `hello` for a connection
   that it does not know. It does not use its list of rooms. It reads each message as a command
   when the command prefix is empty.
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

### CUJ 1: A second process with the plugin id of a connected plugin

* **Given**: the plugin `ping` is connected and authenticated.
* **When**: another process connects and sends a correct `hello` with the id `ping`.
* **Then**: the router asks the socket to close the new connection. The first connection stays
  as it is. After the end of the first connection, the router accepts a new `hello` with `ping`.
* **Covered by**: router case 1.

### CUJ 2: A peer without the token

* **Given**: a peer that can reach the port and does not have the token.
* **When**: it does one of three things. It opens a connection and sends nothing. It sends the
  start of a frame of 1 MiB. Or it opens connections without end.
* **Then**: the socket ends a connection that gives no complete first request in 10 seconds, or
  whose first frame has a payload of more than 4096 bytes. The socket refuses new connections
  while 64 are open.
* **Covered by**: socket cases 1 to 6.

### CUJ 3: A wrong `hello` and a correct one that arrive together

* **Given**: a peer sends two `hello` requests in one packet. The first has a wrong token.
* **When**: the router gets both requests.
* **Then**: the router asks for a close at the first. It returns no action for the second, and
  no connection is authenticated.
* **Covered by**: router cases 2 and 3.

### CUJ 4: A message in a room that is not in the list

* **Given**: the account of the bot is a member of the room `!other:hs`, which is not in
  `RouterState::rooms`.
* **When**: a user sends `!ping` there, and a plugin asks the core to send a message there.
* **Then**: no plugin gets the message or the command. The plugin gets a failure response.
* **Covered by**: router cases 5 and 6.

### Tests outside the CUJs

Codec cases 1 to 6, and router cases 4, 7 and 8.

## Technical Plan (Architecture)

The decisions have a letter for the part (C codec, R router, S socket) and a number.

### The codec (#23)

**C1. `encode_frame` checks what it builds.** Its result becomes
`Result<Vec<u8>, FrameError>`. It returns `FrameError::Empty` for an empty text,
`FrameError::Unexpected(byte)` when the text does not start with `{`, and `FrameError::Oversize`
when the text is longer than `MAX_FRAME`. So `frame_bounds` reads each frame that `encode_frame`
builds.

`encode_response` and `encode_event` already return a `Result`. Their error type is
`serde_json::Error` today. It becomes a new enum, `EncodeError`, with the variants `Json` and
`Frame`.

**C2. The codec refuses a stream of digits.**

`frame_bounds` returns `FrameError::Oversize`
when it read more digits than `MAX_FRAME` has (7), also when no `{` arrived yet. It returns at
the eighth digit and does not read the rest. The limit is a constant that a test compares with
the digits of `MAX_FRAME`. The codec also refuses a size with zeros in front that is longer
than 7 digits. `encode_frame` never writes one.

**C3. The codec refuses the size 0.**

`frame_bounds` returns a new error, `FrameError::Empty`,
for a size of 0, written with 1 to 7 zeros (more zeros give `Oversize`, by C2). Before, it gave
an empty payload, which breaks the rule that a payload starts with `{`. The size 1 stays valid
for the codec. Its payload is `{`, which is not JSON. The reader of the socket ends the
connection for it as for any other payload that is not a request.

**C4. The socket loses its own rule for digits.** With C2, the rule "more than 32 bytes and no
`{`" of the socket can never apply. The same pull request removes `MAX_PREFIX`,
`ReadError::NoFrame` and the reader test for it, and adds a reader test "8 digits give
`Frame(Oversize)`". One rule in the codec replaces two layers.

**C5. A response that is too large does not close the connection.**

With C1, `Oversize` is a
real result of `encode_response`. Today the router turns each encode error into
`CloseConnection`. After this change, the router sends the failure response
`response too large` in place of a response that is too large. It drops an event that is too
large for that one subscriber. Another encode error still closes.

A response carries the name of its request in `did`, and a plugin chooses that name. So the
replacement could be too large again, and it carries at most the first 64 characters of `did`.
The cut falls between characters, never at a byte index: a cut inside a character would be a
panic in the pure function. If the codec still cannot encode the replacement, the router closes
the connection.

**C6. Proofs.**

The Kani harnesses that exist keep their results. The checks of C1 move into a
private function on bytes, `check_payload(&[u8])`, which `encode_frame` calls. The new harnesses
have the form of the ones that exist. They use arrays of a fixed size and printable ASCII bytes
from the helper `ascii()`. They do no UTF-8 check on input of any content.

* For an array of 4 printable ASCII bytes and a length of 0 to 4: `check_payload` succeeds
  exactly when the length is not 0 and the first byte is `{` (unwind 8). The size rule of
  `check_payload` needs more than `MAX_FRAME` bytes, so a unit test checks it.
* The round trip that exists, with the fixed text `{ab`, stays, and a second one with the text
  `{` is new: `frame_bounds` finds exactly the text that `encode_frame` got (unwind 8).
* For 1 to 7 zeros, followed by `{`: `frame_bounds` gives `Empty` (unwind 12).
* For 8 digits of any value, followed by any two bytes: `frame_bounds` gives `Oversize`
  (unwind 12).

`decode_frame` gets no harness. `docs/verification.md` records that a proof through it did not
finish, because of the UTF-8 check on input of any content. It is a thin layer over
`frame_bounds`, and its unit tests stay the check. No harness covers `message.rs`: it is
`serde_json` on text, which is too large for the model checker. We accept both limits.

`Response::with` accepts the keys `did`, `success` and `error`, so a caller can overwrite a
field of the response. Accepted: only the core calls it.

### The router (#24 and #32)

**R1. One connection for each plugin id, and the first one stays.**

When a correct `hello`
names a plugin id that another connection has, the router returns `CloseConnection` for the
new connection. The first one stays as it is. The maintainer chose this on 2027-01-01, in
place of "the new one wins" of the first version of this design. The reason: a second process
with the same id must not push a running plugin out. The cost is in the Risks. The id is free
again when its connection left the state.

**R2. The router forgets a connection when it asks for its close (#32).** `decide` has one place
for this: after it has the list of actions, it removes each connection that a `CloseConnection`
in the list names. So no path can forget it.

**R3. A request for a connection that is not in the state gives no action.** This check comes
first, before the token and before R1. Such a request comes from a connection that is about to
close, or from a fault of the runtime. Before, a correct `hello` got a success response, and
any other request got a `CloseConnection`.

With R2 and R3, the router handles nothing of a connection after it asked for its close.
`PluginDisconnected` for a connection that the router forgot already does nothing.

R2 and R3 do not cover a close that the socket starts. The socket closes a connection whose
queue is full with no word to the router. The requests that the socket read before still reach
the router as requests of an authenticated plugin, until `PluginDisconnected`. This stays in
the Known limits. The window is small: the task of the connection ends at once and reads no
more. So the router handles only the requests that the task read already.

**R4. `RouterState::rooms` is an allow-list.** A message, a reaction or a redaction in a room
that is not in the list gives no action. Each request whose first parameter is a room
(`message`, `message_formatted`, `reply`, `react`, `redact`, `members`) gets the failure
response `room not allowed` for such a room, and no other action. One function does the check
for all six, after the check of the parameters: a request with wrong parameters keeps its old
error. `Connected` and `Disconnected` are not about a room and do not change.

The inbound half is the boundary: the Matrix transport (T11) gives the router the events of
every room that the account is a member of. The outbound half is a guard against a fault of a plugin, not against an
attacker. An entry of the list is a room id (`!…`), because events carry ids.

**R5. An empty command prefix turns commands off.** With an empty `command_prefix`, no message
is a command. `MESSAGE` events still go to the subscribers.

**R6. A second `hello` on an authenticated connection is refused by name.** It gets the failure
response `already authenticated`, in place of `unknown request`, and the connection stays open.

The router has no proofs yet (T15). The rule of R1, at most one connection for each plugin id,
goes on the list of T15.

### The socket (#31)

**S1. At most 64 connections.** `MAX_CONNECTIONS` = 64. The accept loop holds a semaphore with
64 permits, as a local value: one server has one accept loop. It takes a permit before it
starts the task of a connection, and the task gives the permit back when it ends. So the count
is of tasks, and no burst of connections can pass the limit.

With no permit free, the accept loop drops a new connection at once. It logs at `warn` when
the connections reach the limit, once until it accepts a connection again. The router hears nothing
of a dropped connection. A bot has a handful of plugins.

**S2. The first request must come in 10 seconds.** `HELLO_TIMEOUT` = 10 seconds. The time starts
when the socket gave `PluginConnected` to the channel of the runtime. A connection that waits
for a full channel before that holds its place with no time limit. The channel is full only
when the runtime does not keep up.

The limit is one fixed point in time, and bytes that arrive do not move it. A connection that
gave no complete request by then ends, with the cause `NoFirstRequest`. After the first request
there is no time limit: a plugin can be silent for days.

**S3. The payload of the first frame is at most 4096 bytes.**

`MAX_FIRST_FRAME` = 4096. While a
connection gave no request yet, the reader ends it in two cases. A complete frame has a payload
of more than 4096 bytes. Or no frame is complete and the buffer holds more than 4096 + 7 bytes.
The result does not depend on the split of the bytes into packets.

A `hello` is a token, a plugin id and a version. The socket cannot know if the connection is
authenticated, so the rule is about the first frame. The limit ends when the reader read the
first request, and not when the router accepts it. So a peer without the token can send a
small request that is not `hello` and a large frame behind it, before the close of the router
arrives. We accept this: the time is short, and S1 limits the number.

**S4. The outbound queue keeps its limit in frames.** We accept this. The frames come from the
router, for plugins that are authenticated. A limit in bytes would need a counter that the
sender and the writer share.

With C1 the core builds no frame larger than `MAX_FRAME`. That settles the limit "the socket
does not check the size of a frame that it writes". The deployment (T16) puts
the port on a network that only plugins reach.

### The contract

By `docs/versioning.md`, the wire protocol and the Rust API of `hera-proto` are contracts. The
project is before 1.0.0, so a minor version can have these changes. `CHANGELOG.md` names
each under Changed:

* the wire protocol: C2, C3, C5 (the error `response too large`), R1, R3, R4 (the error
  `room not allowed`, and the meaning of an empty list of rooms), R5, R6, S1, S2, S3
* the Rust API: the result of `encode_frame`, `EncodeError`, `FrameError::Empty`.

### The order of the work

Three pull requests against `dev`, in this order: the router (closes #24 and #32), the codec
(closes #23), the socket (closes #31). The codec pull request changes `socket.rs` too (C4), so
the socket pull request comes after it. T11 is on its own branch and also changes
`CHANGELOG.md` and the README of `hera-core`. It merges `dev` after these three.

### Consequences for later tasks

The pull requests add these notes to the plan, under the heading of each task:

* **T11**: the transport gives the events of every joined room, and the router filters (R4).
* **T12**: the list of rooms holds room ids. Refuse an entry that does not start with `!`. Log
  at `warn` at the start when the list is empty, or the command prefix is empty: the router
  cannot log. The tests of T12 and T14 put their room in the list.

  Refuse a token so long that a `hello` does not fit in 4096 bytes. Log each `hello` that ends
  in a close, with its plugin id: the router refuses an id that is in use (R1) and cannot log.
  R2 and R3 decide note (4) "From T10" about #32.

  For `members` and the property responses, `encode_response` now returns
  `EncodeError::Frame(Oversize)`. The runtime sends the failure response `response too large`
  and does not close.
* **T13**: the SDK sends `hello` at once after it connects (S2, S3). After a close that
  follows `hello` it waits before it connects again, longer each time: the plugin id can be in
  use (R1).
* **T15**: the rule of R1 joins the list of proofs.

## Alternatives Considered

### Alternative A: The runtime skips requests of a closed connection (#32)

* **Pros**: The router does not change.
* **Cons**: A rule of the protocol would live in the runtime, outside the pure function and its
  tests.
* **Reason for Rejection**: R2 is two lines in `decide`.

### Alternative B: The new connection wins when a plugin id is in use

* **Pros**: After a crash of its machine, a plugin can come back at once, because the core
  closes the dead connection.
* **Cons**: Two live processes with one id push each other out without end, and each loses its
  subscriptions and commands each time. A rolling update runs two copies for a short time.
* **Reason for Rejection**: The maintainer chose to refuse the second connection. This design
  first had this alternative as its decision, and the router had it from pull request 36 until
  the change.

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
  *Mitigation*: nothing runs yet, and the runtime (T12) fills the list from the configuration. See
  Open Questions.
* **R1 can lock a plugin out.** The core holds a dead connection until it sees its end. That is
  at once when the plugin process ends. It can be long when the machine or the network of the
  plugin fails: no time limit ends a silent connection that is authenticated.

  *Mitigation*: since 2027-01-01 the socket turns on TCP keepalive (30 seconds, then 3 probes
  10 seconds apart). So the system ends a connection to a dead machine after about one minute. Future Improvements has the
  time limit of the protocol for the cases that keepalive does not see.
* **C1 and C3 change the public API of `hera-proto`.** *Mitigation*: no plugin SDK exists yet
  (T13). `CHANGELOG.md` names the changes.
* **S1 lets a peer without the token fill all 64 places.** Each place is free again after 10
  seconds (S2), but a peer that keeps opening connections can keep real plugins out.
  *Mitigation*: the deployment puts the port on a network that only plugins reach. Accepted.
* **The Kani harnesses cannot be run on the development machine.** Kani is not installed there.
  *Mitigation*: the job `kani` of the pull request runs them, and the pull request does not
  merge while it fails. If a new harness does not finish there, the author makes it smaller or
  removes it, and `docs/verification.md` says so.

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

The plan is in [`2027-01-01-protocol-hardening.md`](../superpowers/plans/2027-01-01-protocol-hardening.md).

--------------------------------------------------------------------------------

Drafted with EGM.
