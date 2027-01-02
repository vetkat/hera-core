# The protocol hardening (#23, #24, #31, #32): implementation plan

This plan belongs to the design [`protocol-hardening.md`](../../designs/protocol-hardening.md), which has the reasons.
The work of this plan is complete. This file records the plan.

The lint rules deny `unwrap`, `expect`, `panic!`, `todo!` and `unimplemented!`. Test modules
allow `unwrap` only. The author writes each case that tests a fix first and sees it fail. A
case that fixes what the code does already (router case 4 before R6 changes the text, socket
case 2) has a mark that says so. Each pull request updates the README of its directory, `CHANGELOG.md`, and the
Known limits list.

## Target Files to Create/Modify

### 1. `crates/hera-core/src/router.rs` (Modify), pull request 1

* **Scope**: `decide`, `decide_request`, `decide_hello`, `decide_authed_request`,
  `decide_matrix`.
* **Proposed Changes**: R1 to R6.

**Router cases:**

1. Connection 1 is authenticated as `ping`. A correct `hello` with `ping` on connection 2 gives
   `CloseConnection(2)` only. The state has connection 1 only, as it was. After
   `PluginDisconnected(1)`, the router accepts a correct `hello` with `ping` on a new connection.
2. A `hello` with a wrong token gives `CloseConnection`, and the connection is no longer in the
   state. The same for a first request that is not `hello`.
3. After case 2, a correct `hello` for the same connection gives no action, and the state has no
   connection. The same when that `hello` names the id of a connection that is authenticated:
   that connection stays. A request `rooms` for a connection that was never connected gives no
   action.
4. A second `hello` on an authenticated connection gives the failure response
   `already authenticated`, and the connection stays authenticated.
5. With `rooms` = {`!r:hs`}: a message, a reaction and a redaction in `!other:hs` give no
   action, also when a plugin subscribes and has a command that fits. The same events in
   `!r:hs` give their actions.
6. With `rooms` = {`!r:hs`}: each of `message`, `message_formatted`, `reply`, `react`, `redact`
   and `members` for `!other:hs` gives one failure response with `room not allowed`, and no
   other action. The same requests for `!r:hs` give their actions.
7. With an empty command prefix, the message `ping` gives the `MESSAGE` event to a subscriber
   and no command to a plugin that registered `ping`.
8. A request `message` with no parameters for a connection whose room list is empty gives the
   old error for wrong parameters, not `room not allowed`.

Three tests that exist change. `hello_with_bad_token_closes` and
`hello_rejects_a_plugin_id_with_a_dot` read the connection after the close. They now assert
that it is not in the state. The state helper of the tests gets the room `!r:hs`.
`rooms_query_answers_from_state` sets its own two rooms and expects those two. It clears the
list first.

### 2. `crates/hera-proto/src/frame.rs`, `message.rs`, and their users (Modify), pull request 2

* **Scope**: `encode_frame`, `frame_bounds`, `FrameError`, `encode_response`, `encode_event`,
  the Kani harnesses. `reply` and `event_to` of `router.rs`. `FrameReader` of `socket.rs`.
* **Proposed Changes**: C1 to C6.

**Codec cases:**

1. `encode_frame("{}")` gives `2{}`. `encode_frame("{")` gives `1{`, and `frame_bounds` reads
   it. `encode_frame("[]")` gives `Unexpected(b'[')`. `encode_frame("")` gives `Empty`.
2. `encode_frame` of a text of `MAX_FRAME` bytes that starts with `{` succeeds, and
   `frame_bounds` reads the result. One byte more gives `Oversize`.
3. `frame_bounds` of `1048576` (7 digits, no `{`) gives `Ok(None)`. Of `10485760` (8 digits) it
   gives `Oversize`. Of `00000001` it gives `Oversize`. The digit limit equals the number of
   digits of `MAX_FRAME`.
4. `frame_bounds` of `0{` and of `000{` gives `Empty`. Of `1{` it gives the payload `{`.
5. `encode_response` of a response whose JSON is longer than `MAX_FRAME` gives
   `EncodeError::Frame(Oversize)` (compared with `matches!`).
6. In the router: the response to an unknown request is its name and 52 more bytes. A name of
   `MAX_FRAME` - 52 bytes gives the response `unknown request`. A name of one byte more gives
   one failure response `response too large` to the same connection, with the first 64
   characters of the name as `did`, and no `CloseConnection`.

   Byte 64 of that name is inside a
   character of two bytes. A `MESSAGE` event that is too large gives no action. In the reader
   of the socket: 8 digits give `Frame(Oversize)`.

The test `reader_refuses_digits_without_a_payload` of `socket.rs` goes, with `MAX_PREFIX` and
`NoFrame`. `connection_ends_for_bytes_that_are_not_a_frame` uses `MAX_PREFIX` for its input. It
gets 8 digits and keeps its result. Each caller of `encode_frame` in the tests of `socket.rs`
and `frame.rs` follows the new `Result`.

### 3. `crates/hera-core/src/socket.rs` (Modify), pull request 3

* **Scope**: the constants, `FrameReader`, `Cause`, `accept_loop`, `serve`, `exchange`.
* **Proposed Changes**: S1 to S3.

**Socket cases** (in-memory streams, paused clock):

1. A connection that sends nothing ends after 10 seconds of virtual time, with
   `PluginDisconnected`. At 9 seconds it is still open.
2. A connection that sent one request and then nothing is still open after two hours. (The code
   does this already. The case does not use the helper `within`, whose limit is one hour.)
3. A connection that sends one byte of a valid frame each 3 seconds ends at 10 seconds.
4. A first frame with a payload of 4097 bytes, given in one write, ends the connection, and the
   runtime gets no request. The same frame given one byte at a time: the same result. A first
   frame with a payload of 4096 bytes gives its request, in one write and one byte at a time.
5. After a first request, a frame with a payload of 5000 bytes gives its request.
6. 65 clients connect with no wait between them. The runtime gets `PluginConnected` 64 times,
   and one client reads the end of its stream. After one of the 64 ends, the socket accepts a
   new connection.

The test `connection_ends_when_a_write_takes_too_long` sends a `hello` first, so its end does
not depend on `HELLO_TIMEOUT`, which has the same value as `WRITE_TIMEOUT`.

### 4. The documents

* **Scope**: the Invariants and Known limits of `crates/hera-core/src/README.md` and
  `crates/hera-proto/src/README.md`. Unreleased in `CHANGELOG.md`. `docs/verification.md`.
  `docs/designs/plugin-socket.md`. `docs/superpowers/plans/2026-06-26-hera-core.md`. The doc
  comment of `SocketServer`.
* **Proposed Changes**: each pull request removes the limits that it fixes, states the new
  rules under Invariants, and adds its entries to `CHANGELOG.md` (see "The contract"). The
  codec pull request updates the list of harnesses and the text on `decode_frame` in
  `docs/verification.md`, and the "32 bytes" rule in both READMEs and in the socket design. The
  socket design gets a note at its Risks that points to this document. The plan gets the notes
  of "Consequences for later tasks", and its notes about #32 and the size of a frame are
  updated.

## Verification Plan

* **Compilation/Build**: `cargo build --all --all-features`
* **Unit Tests**: `cargo test --all --all-features`
* **Check of the tests**: once for each pull request, by hand, each change undone with a second
  edit before the next. Commit first.
  * Router: remove the step of R2 (case 2 must fail). Accept a `hello` for an unknown connection
    (case 3); accept a second connection with the same id (case 1); remove
    the room check from `decide_matrix` (case 5); remove it from the requests (case 6); read a
    command with an empty prefix (case 7).
  * Codec: remove the digit limit (case 3). Remove the check of `{` from `encode_frame`
    (case 1); remove its check of the size (case 2); accept the size 0 (case 4); close on a
    response that is too large (case 6).
  * Socket: remove the time limit (case 1). Start the time again at each read (case 3). Apply
    the size limit to each frame (case 5); remove the size limit (case 4); remove the
    connection limit (case 6).
* **Static Analysis & Linting**: `cargo fmt --all -- --check`,
  `cargo clippy --all-targets --all-features -- -D warnings`,
  `RUSTDOCFLAGS="-D rustdoc::broken_intra_doc_links" cargo doc --no-deps --all-features`,
  `npx --yes markdownlint-cli@0.50.1 '**/*.md' --ignore target`
* **Formal verification**: the job `kani` of each pull request. Pull request 2 changes the
  harnesses.
