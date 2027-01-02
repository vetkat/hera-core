# The plugin socket (T10): implementation plan

This plan belongs to the design [`plugin-socket.md`](../../designs/plugin-socket.md), which has the reasons.
The work of this plan is complete. This file records the plan.

The lint rules of the workspace deny `unwrap`, `expect`, `panic!`, `todo!` and `unimplemented!`.
Clippy runs on all targets, so this holds for tests too. The test module of `socket.rs` carries
`#[allow(clippy::unwrap_used)]`, as the test module of `store.rs` does. So tests can use
`unwrap` and nothing else from that list.

A test compares values with `assert_eq!`. That is why file 3 adds
`PartialEq` to `Input`. The helper that waits for an input uses `tokio::time::timeout` and
`unwrap`. `lib.rs` has `#![deny(missing_docs)]`: each public item gets a `///` doc comment.

Work in these phases. Each ends with a build that passes and a commit. Until phase 5 the build
gives `dead_code` warnings for items that only tests use. The lint commands run in phase 7.

1. Files 1 to 4. Check: `cargo test --all --all-features` passes as before.
2. File 5, the reader, and the line `pub mod socket;` of file 6: the tests of the reader first,
   with a `FrameReader` whose `next_request` always gives `None`. All ten cases fail, each on an
   assertion that expects a request or an error. Then write the reader without the `NoFrame`
   rule: case 7 still fails. Then add the rule. The tests pass.
3. File 5, `Writers`: its cases first, with a real `register` and `close` and a `send` that does
   nothing. Case 1 fails. Case 2 passes, because such a stub also satisfies it. Then write
   `send`.
4. File 5, `SocketServer::new`, `writers` and `serve`: the connection cases first, with a
   `serve` that returns at once. The cases fail at the wait for `PluginConnected`, except case
   8, which such a stub also satisfies. Then write the code.
5. File 5, `run` and the listener test, first with a `run` that returns at once: the test fails
   at its wait for `PluginConnected`. Then write `run`.
6. The check of the tests from the Verification Plan.
7. The rest of file 6, and files 7 to 14. Check: the lint commands of the Verification Plan.
8. A review of the whole change against this design and the project rules, as `CLAUDE.md` asks.

The title of the pull request is `feat(core): plugin socket server with bounded queues`.

## Target Files to Create/Modify

### 1. `crates/hera-core/Cargo.toml` (Modify)

* **Scope**: the development dependencies of the crate.
* **Proposed Changes**: add a section:

```toml
[dev-dependencies]
tokio = { workspace = true, features = ["test-util"] }
```

`Cargo.lock` does not change: the feature adds no package.

### 2. `crates/hera-core/src/store.rs` (Modify)

* **Scope**: the helper `locked`.
* **Proposed Changes**: make it `pub(crate)`. Change its doc comment so that it does not speak
  of the store only.

### 3. `crates/hera-core/src/input.rs` (Modify)

* **Scope**: `Input` and `MatrixInput`.
* **Proposed Changes**: add `#[derive(Debug, PartialEq)]` to both, so tests can compare values.
  The types inside them (`Request`, `String`, `Option<String>`, `u64`) have both.

### 4. `crates/hera-core/src/traits.rs` (Modify)

* **Scope**: the effect traits.
* **Proposed Changes**: add the trait `PluginSocket` from the Technical Plan. The trait and
  each method get a doc comment that states the rules of the section "The trait".

### 5. `crates/hera-core/src/socket.rs` (Create)

* **Scope**: the socket.
* **Proposed Changes**: contents, in this order:
  1. the private constants `OUTBOUND_QUEUE` = 256, `WRITE_TIMEOUT` = 10 seconds,
     `READ_CHUNK` = 8192 and `MAX_PREFIX` = 32
  2. `ReadError`
  3. `FrameReader`
  4. `Writers`
  5. the private enum `Cause` with the seven causes of the section "The connection task", with
     `Debug` and `Display`
  6. `SocketServer`
  7. the tests

  The doc comments of `Writers` and `SocketServer` state the limits: 256 frames, 10 seconds,
  and 32 + `MAX_FRAME` bytes.

The loop of `serve`, as a sketch. The code has the loop in a function of its own, `exchange`,
which returns the cause:

```rust
let mut chunk = vec![0u8; READ_CHUNK];
let cause = 'conn: loop {
    tokio::select! {
        read = stream.read(&mut chunk) => match read {
            _ if rx.is_closed() => break Cause::Closed,   // drop the bytes
            Ok(0) => break Cause::Eof,
            Err(e) => break Cause::ReadFailed(e.kind()),
            Ok(n) => {
                reader.extend(&chunk[..n]);
                loop {
                    match reader.next_request() {
                        Ok(Some(req)) => {
                            if self.inbound.send(Input::PluginRequest(id, req)).await.is_err() {
                                break 'conn Cause::RuntimeGone;
                            }
                        }
                        Ok(None) => break,
                        Err(e) => break 'conn Cause::Protocol(e),
                    }
                }
            }
        },
        frame = rx.recv() => match frame {
            None => break Cause::Closed,
            Some(_) if rx.is_closed() => break Cause::Closed,   // drop the frame
            Some(frame) => match timeout(WRITE_TIMEOUT, stream.write_all(&frame)).await {
                Ok(Ok(())) => {}
                Ok(Err(e)) => break Cause::WriteFailed(e.kind()),
                Err(_) => break Cause::WriteTimeout,
            },
        },
    }
};
// step 5: remove the number from the table
drop(stream);
```

`select!` can drop `stream.read` and `rx.recv` without loss of data (both are
cancellation-safe in tokio). `select!` drops the future of the read before it runs a handler, so
the handler can use the stream.

**Reader cases** (plain `#[test]`):

1. One frame gives one request and then `None`.
2. A frame that arrives one byte at a time gives `None` until the last byte, then the request.
3. Two frames in one piece give two requests, in order.
4. Line ends before and between frames change nothing.
5. `x{}` gives `ReadError::Frame`, and so does `1048577{`, a size over `MAX_FRAME`.
6. A frame with the payload `{"x":1}`, which has no action, gives `ReadError::Json`. A correct
   frame in front of it in the same piece comes first.
7. Digits only: 32 digits give `None`. One more digit gives `NoFrame`.
8. A frame with a payload of exactly `MAX_FRAME` bytes, in pieces of 8192 bytes, gives its
   request.
9. 2 MiB of line ends, in pieces, give `None` each time, and the reader reads a frame after
   them.
10. Random pieces: the test joins 200 frames with random parameters (text and whole numbers)
    into one byte string and cuts it at random points. The requests equal the ones that went in. The generator
    is xorshift64 with a fixed seed, a copy of the eight lines in the tests of `store.rs`.

The tests build a frame with `encode_frame(&serde_json::to_string(&request))`. `Request` can be
serialized.

**The cases of `Writers`** (plain `#[test]`):

1. `register(1)`, then 256 calls of `send(1, …)`. The receiving end holds 256 frames. After call
   257 the entry no longer exists: `is_closed()` of the receiving end is true, and `blocking_recv` gives
   the 256 frames and then `None`. (The connection task would drop these frames.)
2. After `send(9, …)` and `close(9)`, for a connection that does not exist, the table is empty.
   After `register(1)`, `close(1)` and `close(1)`, the table is empty and `is_closed()` of the
   receiving end is true.

**Connection cases** (`#[tokio::test(start_paused = true)]`, on `tokio::io::duplex`). A case
starts `serve` with `tokio::spawn` on a copy of the server and keeps the `JoinHandle`. Unless a
case says otherwise, the duplex stream has a buffer of 64 KiB and the inbound channel has room
for 16 inputs.

Three kinds of wait use a helper that fails after one hour of virtual time. They are the wait
for an input, for a `serve` task to return, and for a client to read. So a fault shows as a failed
test and not as a test that hangs. Each case waits for `PluginConnected` before its other steps,
so the connection is in the table. "Then nothing" means: wait for the `serve` task, then
`try_recv` on the inbound channel gives `Empty`.

1. A client connects: `PluginConnected(1)`. It writes a `hello` frame in two pieces, with a
   sleep of 1 ms on the virtual clock between them: `PluginRequest(1, hello)`.

   It drops the stream: `PluginDisconnected(1)`. Then nothing, and the table is empty.
2. A second client starts after `PluginConnected(1)` and gets the number 2. A frame sent to 2
   arrives at the second client. Then `close(1)`: the first client reads the end of the stream
   with no bytes before it.
3. Two `send` calls: the client reads the bytes of both frames, in order.
4. In this order, with no wait between these three steps: `send`, `close`, the client writes a
   `hello` frame. Then the client reads the end of the stream with no frame before it, and
   `PluginDisconnected` arrives with no `PluginRequest` before it. The case does this 50 times,
   each time with a new connection. The buffer of the stream is larger than the frame, so the
   write of the client completes at once. Without the check after a read, the result depends on
   which branch of the `select!` comes first.
5. Three clients, one after the other. The first writes `GET / HTTP/1.1`. The second writes
   33 digits. The third writes a frame with the payload `{"x":1}`. Each reads the
   end of the stream. For each, the inputs are `PluginConnected` and `PluginDisconnected`, and no
   other.
6. A client keeps the stream open and never reads, on a duplex stream with a buffer of 64 bytes.
   The test calls `send` once with a frame of 1 KiB. `PluginDisconnected` arrives after the time
   limit of a write: at least `WRITE_TIMEOUT` and less than one second more, measured with
   `tokio::time::Instant` from the `send` call.
7. `PluginDisconnected` comes last and once, also when the inbound channel is full. The channel
   has room for one input. The client writes three frames in one piece. The test takes
   `PluginConnected` and the first request, so the task has read the piece and waits for room.
   Then the test calls `close` and takes the other inputs: the second and the third request,
   then `PluginDisconnected`, then nothing.
8. The runtime stopped: the test drops the receiving end of the inbound channel before `serve`
   starts, and keeps the client end open. `serve` returns, and the table is empty.
   A second round drops it after `PluginConnected`. The client then writes a frame, and `serve`
   returns.
9. A full queue ends the connection. A client never reads. The test calls `send` 257 times with
   no wait. `PluginDisconnected` arrives with the virtual clock unchanged, and the table is
   empty.

**The listener test** (`#[tokio::test]`, real loopback, each wait within 10 seconds of real
time). These 10 seconds are a limit of the test, and not `WRITE_TIMEOUT`. The steps:

1. Bind `127.0.0.1:0` and start `run`.
2. Connect a `TcpStream` and write a `hello` frame.
3. Expect `PluginConnected` and `PluginRequest`.
4. Call `send` and read the frame back.
5. Drop the client and expect `PluginDisconnected`.

### 6. `crates/hera-core/src/lib.rs` (Modify)

* **Scope**: the module list and the crate comment.
* **Proposed Changes**: add `pub mod socket;` with a doc comment. The crate comment needs no
  change if it only names the parts.

### 7. `crates/hera-core/src/README.md` (Modify)

* **Scope**: all five sections.
* **Proposed Changes**:

  the Overview says that the socket exists and that nothing connects it to
  the router yet. The sentence "The runtime, the socket server and the Matrix transport are not
  in this directory yet" loses the socket server, and the next sentence says T11 and T12.

  Interface gets `pub mod socket` in the line of `lib.rs`, `socket.rs` and `PluginSocket`.
  Invariants gets the order of the inputs of one connection, the limits from the section "Limits
  of one connection", and the rule that the socket logs no frame bytes. Its paragraph "Known limits"
  gets the accepted risks from Risks, with issues #31 and #32. Side Effects gets the TCP
  listener, the tasks and the log lines. The socket is the first code that logs. Verification
  names the listener test as the one test on the loopback interface.

### 8. `crates/hera-core/README.md` (Modify)

* **Scope**: the Overview sentence "For now it holds the router … and the property store", and
  the line on `src`.
* **Proposed Changes**: add the socket to both.

### 9. `crates/README.md` (Modify)

* **Scope**: the line on `hera-core`.
* **Proposed Changes**: it names the socket.

### 10. `README.md` (Modify)

* **Scope**: the sentence near "not written yet" that lists T10 to T16. The line "`hera-core`
  (router)". Under Global Invariants, "The property store is the one part of `crates/` that
  does I/O". Global Side Effects.
* **Proposed Changes**: the list starts at T11. The line names the socket with the router. The socket
  does I/O too. Global Side Effects gets the TCP listener, which nothing starts until T12.

### 11. `crates/hera-proto/src/README.md` (Modify)

* **Scope**: Known limits, the digits-only point.
* **Proposed Changes**: add that the socket of `hera-core` bounds its buffer.

### 12. `CHANGELOG.md` (Modify)

* **Scope**: Unreleased, Added.
* **Proposed Changes**: the plugin socket server, with its limits.

### 13. `ROADMAP.md` (Modify)

* **Scope**: the line of T10.
* **Proposed Changes**: tick it.

### 14. `docs/superpowers/plans/2026-06-26-hera-core.md` (Modify)

* **Scope**: notes under three headings, and one table row.
* **Proposed Changes**:
  * Under "Task 10": this design replaces the shape in the plan, with a link.
  * Under "Task 12": the runtime uses the trait `PluginSocket` and not a shared map, and adds the
    fake. It gives the socket no frame larger than `MAX_FRAME` plus its size digits. It has a test with a burst of 500 messages to a plugin that reads; if the plugin loses
    its connection, T12 gives other tasks a turn after each input, or raises `OUTBOUND_QUEUE`.
    Issue #32 decides whether the router or the runtime ignores the requests of a connection that
    the core closed.
  * Under "Task 16", at the existing rule that only plugins reach the protocol port: the reason.
    The socket has no limit on connections (issue #31). The note names no network product.
  * In the coverage table at the end, the row with "traits + fakes" gets, after `9, 10, 11`, the
    words "; the fake socket in 12".

## Verification Plan

* **Compilation/Build**: `cargo build --all --all-features`
* **Unit Tests**: `cargo test --all --all-features`.
* **E2E/Integration**: the listener test. The full loop with a plugin is T14.
* **Check of the tests**: Do this once, by hand. Five changes, each undone before the next.
  1. Remove the `NoFrame` check from the reader. Reader case 7 must fail, and connection case 5
     must fail by the helper.
  2. Replace the time limit of the write with a plain `write_all`. Connection case 6 must fail,
     by the helper.
  3. In `Writers::send`, ignore a full queue and keep the connection. Case 1 of `Writers` and
     connection case 9 must fail.
  4. Remove the arm `_ if rx.is_closed()` of the read. Connection case 4 must fail.
  5. Ignore a failed send of `PluginConnected` in step 3 and go on to the loop. Connection case
     8 must fail by the helper.
* **Static Analysis & Linting**: `cargo fmt --all -- --check`,
  `cargo clippy --all-targets --all-features -- -D warnings`,
  `RUSTDOCFLAGS="-D rustdoc::broken_intra_doc_links" cargo doc --no-deps --all-features`,
  `npx --yes markdownlint-cli@0.50.1 '**/*.md' --ignore target`
* **Formal verification**: None for T10. The project rule asks for proofs on the framing code of
  `hera-proto` and on the router. T10 changes the logic of neither. It adds two derives to
  `Input` and `MatrixInput`.
