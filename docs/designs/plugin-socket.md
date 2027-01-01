# Plugin socket (T10)

* **Author:** Vetkat, drafted by Claude
* **Status:** In Review
* **Date:** 2027-01-01

--------------------------------------------------------------------------------

## Overview

Hera is a chat bot for Matrix. It has a core, which is one process, and plugins, which are
separate processes in any language. A plugin connects to the core over TCP. The two exchange
frames: a decimal size, then a JSON object of that size, at most 1 MiB. The part of the core that
decides what to do with a request is the router. The router is pure: it does no input or output.
It takes one `Input` value and returns a list of `Action` values. A second part, the runtime
(task T12), will perform the actions.

Nothing reads or writes a socket yet. This design adds the part that does: the plugin socket. It
accepts connections, gives each a number (`ConnId`), turns the bytes that arrive into `Input`
values for the runtime, and writes the frames that the runtime gives it.

This is task T10 of the [implementation plan](../superpowers/plans/2026-06-26-hera-core.md)
(heading "Task 10") and [issue #3](https://github.com/vetkat/hera-core/issues/3). The runtime that
connects the socket to the router is task T12 and is not part of this design.

## The Problem

The plan gives the shape of the socket server in a few lines and leaves these points open. Each
one decides how the bot behaves when a plugin is slow, wrong or hostile.

1. **A stream is not a list of frames.** TCP delivers bytes in pieces of any size. One read can
   hold half a frame or five frames. The decoder `decode_frame` in
   [frame.rs](../../crates/hera-proto/src/frame.rs) answers "not complete yet" for a piece of a
   frame, and the caller must keep the bytes. The decoder answers "not complete yet" for ever to a
   peer that sends only digits, or only line ends
   ([issue #23](https://github.com/vetkat/hera-core/issues/23)). A reader that keeps all bytes
   until a frame is complete then grows without limit.
2. **A plugin that does not read.** The runtime is one loop. If that loop waits for a plugin to
   take a frame, one plugin that stops reading stops the bot for all plugins.
3. **Close.** The router asks for a close with `Action::CloseConnection`, for example after a
   wrong token. The router keeps its record of the connection until it gets
   `Input::PluginDisconnected`. So each connection must produce that input exactly once, also when
   the core itself closed it.
4. **Tests.** The project rule says that tests never use the real network. The test in the plan
   binds a TCP listener. Issue #3 asks for that test in so many words.

## Goals

* The runtime gets, for each connection: one `PluginConnected`, then each request in the order in
  which the plugin sent it, then one `PluginDisconnected`. Nothing for that connection comes after
  `PluginDisconnected`.
* Frames for one connection are written in the order in which the runtime gave them.
* The runtime never waits for a plugin. Giving a frame to the socket and closing a connection
  return at once.
* The memory that one connection can hold is bounded, whatever the peer sends or does not read.
* A peer that breaks the protocol is disconnected. The core does not panic on any input.
* All behavior of one connection is tested on in-memory streams.

## Non-Goals

* **The runtime.** Calling `decide` and performing the actions is T12.
* **A fake socket for the tests of the runtime.** T12 is its first user and adds it.
* **A limit on the number of connections, and a time limit for a silent connection.** See Risks.
* **TLS, and a Unix socket.** The listener is plain TCP, as in the plan.
* **A clean shutdown of the server.** The process ends; nothing drains.
* **Changes to `hera-proto`.** The fix for the digits-only stream is in the reader of the socket.
  The other points of issue #23 stay open.
* **Changes to the router.** One limit of the router that this work found is in Risks.

## Open Questions

None.

## Critical User Journeys (CUJs)

### CUJ 1: A plugin connects and sends `hello`

The plugin opens a TCP connection and sends `41{"do":"hello","params":["token","ping"]}`. The
bytes arrive in two pieces. The runtime gets `PluginConnected(1)` and then
`PluginRequest(1, hello)`. The plugin ends. The runtime gets `PluginDisconnected(1)`.

Covered by: reader cases 1 to 3, connection cases 1 and 2.

### CUJ 2: The runtime answers a plugin

The runtime calls `send(1, frame)` twice. The plugin reads the bytes of the first frame, then the
bytes of the second, with nothing between them.

Covered by: connection case 3.

### CUJ 3: The router refuses a plugin

The plugin sends a wrong token. The runtime calls `close(1)`. The plugin sees the end of the
stream. The runtime gets `PluginDisconnected(1)` and removes its record.

Covered by: connection case 4.

### CUJ 4: A peer sends bytes that are not a frame

A peer sends `GET / HTTP/1.1`. The socket ends the connection. A second peer sends digits for
ever; the socket ends that connection when it holds about 1 MiB.

Covered by: reader cases 5 to 8, connection case 5.

### CUJ 5: A plugin stops reading

A plugin subscribed to each message and then stops reading. The bot keeps working for all other
plugins. When 64 frames wait for the plugin, the socket closes the connection. The connection
ends at most 10 seconds later.

Covered by: connection cases 7 and 8.

## Technical Plan (Architecture)

```mermaid
flowchart LR
    P[plugin] -- bytes --> C[connection task]
    C -- bytes --> P
    C -- Input --> R[runtime, T12]
    R -- "send, close" --> W[Writers]
    W -- frames, bounded queue --> C
    L[accept loop] -- new stream --> C
```

The new module `socket.rs` has three parts: a reader without I/O, the connection task, and the
accept loop. The trait `PluginSocket` in `traits.rs` is what the runtime will see.

### The trait

```rust
pub trait PluginSocket: Send + Sync {
    fn send(&self, conn: ConnId, frame: Vec<u8>);
    fn close(&self, conn: ConnId);
}
```

Both methods return at once and cannot fail for the caller:

* `send` puts the frame in the queue of the connection. If the connection does not exist, nothing
  happens: the plugin is gone, and its `PluginDisconnected` is in the inbound channel or was
  handled. If the queue is full, `send` drops the frame and closes the connection, as `close`
  does.
* `close` removes the connection from the table. Frames that are in the queue are still written.
  Then the connection ends. A second `close`, or a `close` of a number that does not exist, does
  nothing.

The methods are not `async`, because they never wait. The trait has no error type, because the
runtime could do nothing with an error other than log it, and the implementation logs.

### The reader

`FrameReader` is private to `socket.rs`. It holds the bytes that arrived and are not used yet. It
does no I/O, so its tests are plain function calls.

```rust
struct FrameReader { buf: Vec<u8>, pos: usize }

enum ReadError {
    Frame(FrameError),   // the decoder refused the bytes
    Json,                // the payload is not a request
    TooLong,             // more bytes than a frame can have, and no frame yet
}

impl FrameReader {
    fn extend(&mut self, bytes: &[u8]);
    fn next_request(&mut self) -> Result<Option<Request>, ReadError>;
}
```

`extend` appends the bytes. `next_request` gives the next complete request, or `None` when the
bytes that are left are the start of a frame. The caller calls it until it gives `None` or an
error.

* `next_request` runs `decode_frame` on the bytes from `pos` and moves `pos` past the frame. It
  does not remove bytes from the front for each frame, because that moves the rest of the buffer
  each time.
* When the answer is `None`, it removes the used bytes and the line ends at the front, and sets
  `pos` to 0. `decode_frame` skips line ends before a frame, so this changes no result.
* Then, if more than `MAX_FRAME + 32` bytes are left, it gives `TooLong`. A complete frame is at
  most 7 digits and `MAX_FRAME` bytes. The 32 leaves room for zeros in front of the size. This
  ends the digits-only stream of issue #23.
* A payload that `serde_json` cannot read as a `Request` gives `Json`. The requests before it in
  the same piece were given first.
* After an error the reader is not used again.

### The connection task

`SocketServer::serve` handles one connection, on any stream:

```rust
pub async fn serve<S>(&self, stream: S)
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static;
```

The steps:

1. Take the next number from a counter. The counter starts at 1 and only goes up.
2. Make the queue for outbound frames: a bounded channel of `OUTBOUND_QUEUE` = 64 frames. Put the
   sending end in the table of `Writers`, under the number.
3. Send `PluginConnected(id)` to the runtime.
4. Loop, waiting for one of two things:
   * **Bytes arrive.** Give them to the reader and send a `PluginRequest` for each request. The
     end of the stream, a read error or a `ReadError` ends the loop.
   * **A frame is in the queue.** Write it, within `WRITE_TIMEOUT` = 10 seconds. A write error or
     the time limit ends the loop. If the queue is empty and its sending end is gone (`close`),
     the loop ends.
5. Remove the number from the table.
6. Send `PluginDisconnected(id)` to the runtime.

The order of steps 2 and 3 matters: when the runtime sees `PluginConnected`, it can already send.
Step 6 is the last thing the task does, so nothing follows it.

The inbound channel to the runtime is bounded. When it is full, the task waits. It then reads no
more bytes, so the plugin waits too. This is the wanted behavior: a plugin cannot send faster than
the runtime works. While the task waits there, it writes no frames. The runtime never waits for
the socket, so the two cannot block each other.

If the runtime is gone (the inbound channel is closed), the task ends.

The task logs a connect, and a disconnect with its cause. It never logs bytes of a frame: the
first frame of a plugin holds the token.

### Writers

```rust
#[derive(Clone, Default)]
pub struct Writers { /* Arc<Mutex<HashMap<ConnId, mpsc::Sender<Vec<u8>>>>> */ }
```

`Writers` implements `PluginSocket`. `send` uses `try_send`, which does not wait. `close` removes
the entry; dropping the sending end is the signal for the task. The lock is a `std::sync::Mutex`
that is held for one map operation and never across an `.await`. A poisoned lock is recovered, as
in the property store. The helper for that, `locked`, moves from `store.rs` to a new module
`lock.rs` so both can use it.

### The server and the accept loop

```rust
#[derive(Clone)]
pub struct SocketServer { /* inbound sender, Writers, counter */ }

impl SocketServer {
    pub fn new(inbound: mpsc::Sender<Input>) -> Self;
    pub fn writers(&self) -> Writers;
    pub async fn serve<S>(&self, stream: S);
    pub async fn run(self, listener: TcpListener) -> anyhow::Result<()>;
}
```

`run` accepts connections for ever and starts one task with `serve` for each. When `accept` gives
an error, `run` logs it, waits 100 ms and goes on. Such an error is about one connection, or about
a lack of file descriptors; the wait keeps the loop from spinning in the second case. `run` never
returns `Ok`; the return type leaves room for an error that must end the server.

### Limits of one connection

| What | Limit |
| --- | --- |
| Bytes held by the reader | `MAX_FRAME + 32`, plus one read of 8 KiB |
| Frames that wait for the plugin | 64, each at most what the runtime gives |
| Time for one write | 10 seconds |

## Alternatives Considered

### Alternative A: The shared map of the plan, with no trait

The plan gives the runtime an `Arc<Mutex<HashMap<ConnId, Sender>>>` and lets it look up the
sender. The runtime then decides what a full queue means, and each test of the runtime needs real
channels. With the trait, that rule is in one place and is tested here, and T12 can test with a
fake that records calls. The project rules also name `PluginSocket` as one of the three effect
traits.

### Alternative B: `send` waits when the queue is full

This is problem 2: one plugin stops the loop. A queue without a bound moves the problem to
memory. Dropping a frame and keeping the connection would give the plugin a stream with a hole,
which it cannot detect.

### Alternative C: Two tasks for each connection, one to read and one to write

The plan does this. The two tasks then must tell each other about the end, and the order of
`PluginDisconnected` against the last request needs care. One task that waits for both things has
one end and one place that sends `PluginDisconnected`. The cost: the task does not write while it
waits for the runtime to take a request.

### Alternative D: Answer a bad frame with a failure response

A response echoes the action of the request, and a payload that is not a request has none. After
a framing error the position of the next frame is unknown, so the connection cannot go on. For a
JSON payload with a wrong shape it could go on. The design closes in both cases: one rule, and a
log line tells the operator the cause.

### Alternative E: The reader in `hera-proto`

The SDK for plugins (T13) needs the same work for responses and events. A reader that gives
payloads as text could serve both. It would be public API of `hera-proto`, and the project rules
ask for a Kani harness on codec code. T13 can move it when it has the second user.

### Alternative F: No time limit for a write

Without it, a plugin that does not read keeps its connection, a task and up to 64 frames until
its TCP connection dies. That can be never. The time limit is one line and one test.

## Risks & Mitigations

* **Who can connect.** Anyone who can reach the port can open connections. Nothing limits their
  number, and a connection that sends nothing stays open. Each costs a task and a file descriptor,
  not more than the limits above in memory. *Mitigation*: the deployment puts the port on a
  network that only plugins reach; T16 writes the manifests. A limit and a time limit for the
  first frame are in Future Improvements and in a new issue.
* **Requests after a close.** `close` does not stop requests that the task already read. The
  router keeps a connection in its state after it asked for a close, until `PluginDisconnected`.
  So a peer that sends a wrong `hello` and a correct one in the same piece is closed, and the
  router still handles the second `hello` and marks the connection authenticated. The peer gets
  nothing for it: its connection is gone from the table. No frame reaches it and no harm follows
  in the router as it is, but the rule "closed means ignored" belongs in the router.
  *Mitigation*: a new issue for the router. Not changed here.
* **The test on a real listener.** The project rule says no real network in tests; issue #3 asks
  for a test on an ephemeral listener. Without one, nothing runs `run`. *Mitigation*: all behavior
  is tested in memory. One test binds `127.0.0.1:0` and checks connect, `hello` and disconnect
  through `run`. It needs no network outside the machine and no fixed port. The pull request names
  it as the one exception, for the maintainer to refuse.
* **The last frame before a close can be lost.** The task closes the stream after the last write.
  If the plugin sent bytes that the core did not read, TCP can reset the connection, and the
  plugin can miss the last frame. *Mitigation*: accepted. The router sends no response together
  with a close today.
* **A slow plugin loses its connection.** 64 frames is a guess. A plugin that is slow for a short
  time during a burst of messages is disconnected and must connect again. *Mitigation*: the
  number is a constant in one place. The log line names the cause.
* **Virtual time in tests.** The tests of the time limit use the paused clock of tokio
  (`start_paused`), which needs the feature `test-util` as a development dependency. No test
  waits in real time.
* **Rollout and rollback.** Nothing uses the socket until T12, so this change has no effect on a
  running bot.

## Additional Resources

* [Implementation plan](../superpowers/plans/2026-06-26-hera-core.md), headings "Task 10" and
  "Task 12".
* [SUPER-SPIRALS](../SUPER-SPIRALS.md): effects behind traits, logic without I/O.
* [CLAUDE.md](../../CLAUDE.md): the standing rules for each change.
* [Property store design](property-store.md): the design of T9, for the form.

## Future Improvements

* **Limits for hostile peers**: a maximum number of connections, and a time limit for the first
  frame.
* **The reader in `hera-proto`**: when the SDK (T13) needs it.

--------------------------------------------------------------------------------

## Detailed Implementation Plan

The lint rules of the workspace deny `unwrap`, `expect`, `panic!`, `todo!` and `unimplemented!`
in all code, tests included. The test module of `socket.rs` carries
`#[allow(clippy::unwrap_used)]`, as the other test modules do, so tests can use `unwrap` and
nothing else from that list. A test compares values with `assert_eq!`; that is why file 3 adds
`PartialEq` to `Input`. `lib.rs` has
`#![deny(missing_docs)]`: each public item gets a `///` doc comment.

Work in these phases. Each ends with a build that passes and a commit.

1. Files 1 to 4. Check: `cargo test --all` passes as before.
2. File 5, the reader: the tests of the reader first, with a `FrameReader` whose `next_request`
   always gives `None`. Cases 1 to 9 fail on their assertions, except the cases that expect
   `None`. Then write the reader. The tests pass.
3. File 5, `Writers`, `SocketServer::new`, `writers` and `serve`: the connection cases first,
   with a `serve` that returns at once. The cases fail. Then write the code. The tests pass.
4. File 5, `run` and the listener test. The test fails to compile without `run`; that is the
   expected failure.
5. The check of the tests from the Verification Plan.
6. Files 6 to 12. Check: the lint commands of the Verification Plan.

The title of the pull request is `feat(core): plugin socket server with bounded queues`.

### Target Files to Create/Modify

#### 1. `crates/hera-core/Cargo.toml` (Modify)

Add a section:

```toml
[dev-dependencies]
tokio = { workspace = true, features = ["test-util"] }
```

#### 2. `crates/hera-core/src/lock.rs` (Create)

Move `locked` from `store.rs` here, unchanged, as `pub(crate) fn locked`. `store.rs` imports it.
Add `mod lock;` to `lib.rs`.

#### 3. `crates/hera-core/src/input.rs` (Modify)

Add `#[derive(Debug, Clone, PartialEq)]` to `Input` and `MatrixInput`, so tests can compare
values.

#### 4. `crates/hera-core/src/traits.rs` (Modify)

Add the trait `PluginSocket` from the Technical Plan, with a doc comment on the trait and on each
method that states the rules of the section "The trait".

#### 5. `crates/hera-core/src/socket.rs` (Create)

Contents, in this order: the constants `OUTBOUND_QUEUE`, `WRITE_TIMEOUT` (both `pub`) and the
private `READ_CHUNK` = 8192 and `MAX_BUFFERED` = `MAX_FRAME + 32`; `ReadError`; `FrameReader`;
`Writers`; `SocketServer`; the tests.

The loop of `serve`, as a sketch:

```rust
let (mut rd, mut wr) = tokio::io::split(stream);
let mut chunk = vec![0u8; READ_CHUNK];
let cause = 'conn: loop {
    tokio::select! {
        read = rd.read(&mut chunk) => match read {
            Ok(0) => break Cause::Eof,
            Err(_) => break Cause::ReadFailed,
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
            Some(frame) => match timeout(WRITE_TIMEOUT, wr.write_all(&frame)).await {
                Ok(Ok(())) => {}
                Ok(Err(_)) => break Cause::WriteFailed,
                Err(_) => break Cause::WriteTimeout,
            },
        },
    }
};
```

`rd.read` and `rx.recv` can be dropped by `select!` without loss of data (both are
cancellation-safe in tokio).

Tests of the reader (plain `#[test]`):

1. One frame gives one request and then `None`.
2. A frame given one byte at a time gives `None` until the last byte, then the request.
3. Two frames in one piece give two requests, in order.
4. Line ends before and between frames change nothing.
5. `x{}` gives `ReadError::Frame`.
6. A frame with the payload `{"x":1}`, which has no action, gives `ReadError::Json`. A correct
   frame in front of it in the same piece is given first.
7. Digits only: after `MAX_BUFFERED + 1` digits the answer is `TooLong`. Before that it is `None`.
8. A frame of exactly `MAX_FRAME` bytes, given in pieces of 8192 bytes, gives its request.
9. 2 MiB of line ends, in pieces, give `None` each time.
10. Random pieces: 200 frames with random parameters are joined into one byte string and cut at
    random points (xorshift64, fixed seed). The requests equal the ones that went in.

Tests of the connection (`#[tokio::test(start_paused = true)]`, on `tokio::io::duplex`). Each
test waits for an input with a helper that fails after one hour of virtual time, so a fault shows
as a failed test and not as a test that hangs.

1. A client connects: `PluginConnected(1)`. It writes a `hello` frame in two pieces:
   `PluginRequest(1, hello)`. It drops the stream: `PluginDisconnected(1)`. After that the channel
   holds nothing for the connection, and a `send(1, …)` does nothing.
2. Two clients get the numbers 1 and 2. A frame sent to 2 arrives at the second client only.
3. Two `send` calls: the client reads the bytes of both frames, in order.
4. `send`, `send`, `close`: the client reads both frames and then the end of the stream. Then
   `PluginDisconnected`.
5. A client writes `x{}`: it reads the end of the stream; `PluginDisconnected`.
6. `send` and `close` for a number that does not exist do nothing, and a second `close` does
   nothing.
7. A client that never reads, on a duplex stream of 64 bytes: the test calls `send` with a frame
   of 1 KiB until 64 frames are refused or taken, 66 calls in all. Then `PluginDisconnected`
   arrives, and a further `send` does nothing.
8. A client that never reads, one `send` of 1 KiB: `PluginDisconnected` arrives after the time
   limit. The test reads the virtual clock before and after: the difference is `WRITE_TIMEOUT`.
9. The inbound channel is dropped by the test: `serve` returns.

The listener test (`#[tokio::test]`, real loopback): bind `127.0.0.1:0`, start `run`, connect a
`TcpStream`, write a `hello` frame, expect `PluginConnected` and `PluginRequest`, call `send` and
read the frame back, drop the client, expect `PluginDisconnected`.

#### 6. `crates/hera-core/src/lib.rs` (Modify)

Add `mod lock;` and `pub mod socket;` with a doc comment. Change the crate comment if it says the
socket server does not exist.

#### 7. `crates/hera-core/src/README.md` (Modify)

Overview, Interface, Invariants, Side Effects and Verification get the socket: the public items,
the order of the inputs of one connection, the limits of the table above, the rule that no frame
bytes are logged, and the known limits from Risks.

#### 8. `crates/hera-core/README.md`, `crates/README.md`, `README.md` (Modify)

Where they say that the socket server does not exist yet, say what exists now.

#### 9. `crates/hera-proto/src/README.md` (Modify)

Under Known limits, at the digits-only point: the socket of `hera-core` bounds its buffer.

#### 10. `CHANGELOG.md` (Modify)

Under Unreleased, Added: the plugin socket server, with its limits.

#### 11. `ROADMAP.md` (Modify)

Tick T10.

#### 12. `docs/superpowers/plans/2026-06-26-hera-core.md` (Modify)

A note under "Task 10" that this design replaces the shape in the plan, with a link. A note under
"Task 12": the runtime uses the trait `PluginSocket` and not a shared map, and adds the fake.

### Verification Plan

* **Compilation/Build**: `cargo build --all --all-features`
* **Unit Tests**: `cargo test --all --all-features`.
* **Check of the tests**: Do this once, by hand. Three changes, each undone before the next.
  1. Remove the `TooLong` check from the reader. Reader case 7 must fail.
  2. Replace the time limit of the write with a plain `write_all`. Connection cases 7 and 8 must
     fail, by the one-hour limit of the helper.
  3. In `Writers::send`, ignore a full queue and keep the connection. Connection case 7 must fail.
* **Static Analysis & Linting**: `cargo fmt --all -- --check`,
  `cargo clippy --all-targets --all-features -- -D warnings`,
  `RUSTDOCFLAGS="-D rustdoc::broken_intra_doc_links" cargo doc --no-deps --all-features`,
  `npx --yes markdownlint-cli@0.50.1 '**/*.md' --ignore target`
* **Formal verification**: None for this task. The project rule asks for proofs on the framing
  code of `hera-proto` and on the router. This task changes neither.

--------------------------------------------------------------------------------

Drafted with EGM.
