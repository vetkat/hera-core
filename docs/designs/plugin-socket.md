# Plugin socket (T10)

* **Author:** Vetkat, drafted by Claude
* **Status:** In Review
* **Date:** 2027-01-01

--------------------------------------------------------------------------------

## Overview

Hera is a chat bot for Matrix. It has a core, which is one process, and plugins, which are
separate processes in any language. A plugin connects to the core over TCP. The two exchange
frames. A frame is a decimal size and then a JSON object of that size, the payload. The largest
payload is `MAX_FRAME`, 1 MiB, a constant of the crate `hera-proto`. Line ends (the bytes `\n`
and `\r`) can stand in front of a frame; the decoder skips them. The first request of a plugin is
`hello`, with a secret token and the name of the plugin.

The part of the core that decides what to do with a request is the router. The router is pure: it
does no input or output. Its function `decide` takes one `Input` value and returns a list of
`Action` values. It checks the token of a `hello`. A second part, the runtime (task T12), will
perform the actions.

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
* **Code changes to `hera-proto`.** The fix for the digits-only stream is in the reader of the socket.
  The other points of issue #23 stay open.
* **Changes to the logic of the router.** `Input` gets two derives for the tests. One limit of
  the router that this work found is in Risks.

## Open Questions

* **The test on a real listener.** The project rule says no real network in tests. Issue #3 asks
  for a test on an ephemeral listener, and without one no test runs `run`. This design keeps one
  such test on `127.0.0.1:0`, as the one named exception. It uses the real network of the
  machine and the real clock: each wait in it has a limit of 10 seconds, so a fault does not
  hang. The other choice is to cut it; `run` then has no test until T14, the reference plugin
  with a test of the full loop, uses a real socket. The maintainer decides in the pull request.

## Critical User Journeys (CUJs)

### CUJ 1: A plugin connects and sends `hello`

The plugin opens a TCP connection and sends `40{"do":"hello","params":["token","ping"]}`. The
bytes arrive in two pieces. The runtime gets `PluginConnected(1)` and then
`PluginRequest(1, hello)`. The plugin ends. The runtime gets `PluginDisconnected(1)`.

Covered by: reader cases 1 to 3, connection case 1.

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
ever; the socket ends that connection when it holds about 1 MiB. A third sends a frame whose
payload is JSON but not a request; the socket ends that connection too. For each of them the
runtime gets `PluginConnected` and `PluginDisconnected`, and nothing between.

Covered by: reader cases 5 to 7, connection case 5.

### CUJ 5: A plugin stops reading

A plugin subscribed to each message and then stops reading. The bot keeps working for all other
plugins. The connection ends in one of two ways. If one write makes no progress for 10 seconds,
the socket ends the connection. If the runtime gives a frame while 64 wait in the queue, the
socket drops that frame and closes the connection; it then ends within the time limit of a close
(see the table of limits).

Covered by: connection cases 7 and 8, and the case of `Writers`.

Not tied to a CUJ: reader cases 4 and 8 to 10, connection cases 2, 6 and 9, and the listener
test.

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
  happens: the connection has ended or is closing, and its `PluginDisconnected` has come or will
  come. If the queue is full, `send` drops the frame, logs that, and closes the connection, as
  `close` does.
* `close` removes the connection from the table. Bytes that the task reads after that are
  dropped. Requests that it read before are still given to the runtime (see Risks). Frames that
  are in the queue are still written, as far as the plugin takes them within the time limit of a
  close (see the connection task). Then the connection ends. A second `close`, or a `close` of a number that does not exist, does
  nothing.

The methods are not `async`, because they never wait. The trait has no error type, because the
runtime could do nothing with an error other than log it, and the implementation logs.

### The reader

`FrameReader` is private to `socket.rs`. It holds the bytes that arrived and are not used yet. It
does no I/O, so its tests are plain function calls.

```rust
struct FrameReader { buf: Vec<u8> }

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

* `next_request` runs `decode_frame` on the buffer and removes the bytes of the frame from the
  front.
* When the answer is "not complete", it removes the line ends at the front. `decode_frame` skips
  line ends before a frame, so this changes no result. A plugin that sends a line end from time to
  time to keep its connection alive then never fills the buffer.
* Then, if more than `MAX_FRAME + 32` bytes are left, it gives `TooLong`. A complete frame is at
  most 7 digits and `MAX_FRAME` bytes. The 32 leaves room for zeros in front of the size. This
  ends the digits-only stream of issue #23.
* A payload that `serde_json` cannot read as a `Request` gives `Json`. The requests before it in
  the same piece were given first.
* After an error the reader is not used again.

### The connection task

`SocketServer::serve` handles one connection, on any stream:

```rust
async fn serve<S>(&self, stream: S)
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static;
```

The steps:

1. Take the next number from a counter. The counter starts at 1 and only goes up. It is an
   `Arc<AtomicU64>`, shared by all copies of the server, as the table of `Writers` is.
2. Make the queue for outbound frames: a bounded channel of `OUTBOUND_QUEUE` = 64 frames. Put the
   sending end in the table of `Writers`, under the number.
3. Send `PluginConnected(id)` to the runtime.
4. Loop, waiting for one of two things:
   * **Bytes arrive.** If the sending end of the queue is gone by now, drop the bytes. If not,
     give them to the reader and send a `PluginRequest` for each request. The end of the stream,
     a read error or a `ReadError` ends the loop.
   * **A frame is in the queue.** Write it, within `WRITE_TIMEOUT` = 10 seconds. A write error or
     the time limit ends the loop. If the queue is empty and its sending end is gone (`close`),
     the loop ends.

   At the top of each turn the task looks whether the sending end is gone (`rx.is_closed()`). If
   so, the connection is closing: the task no longer waits for bytes, and all writes that are left
   share one time limit of `WRITE_TIMEOUT` from the moment the task sees the close. The task sees
   it at its next turn. Two things can delay that turn: a write in progress, by at most
   `WRITE_TIMEOUT`, and the runtime, while it takes the requests of a piece that the task had
   already read. So a connection ends at most 2 x `WRITE_TIMEOUT` after a close, plus that time
   of the runtime.

   The `select!` is not `biased`: when bytes and a frame are both ready, either can come first.
5. Remove the number from the table.
6. Send `PluginDisconnected(id)` to the runtime.

The order of steps 2 and 3 matters: when the runtime sees `PluginConnected`, it can already send.
Step 6 is the last thing the task does, so nothing follows it.

The inbound channel to the runtime is bounded. When it is full, the task waits. It then reads no
more bytes, so the plugin waits too. This is the wanted behavior: a plugin cannot send faster than
the runtime works. While the task waits there, it writes no frames. The runtime never waits for
the socket, so the two cannot block each other.

If the runtime is gone (the inbound channel is closed), the task ends. This holds in steps 3, 4
and 6; no input is sent then.

The task logs a connect, and a disconnect with its cause. The causes are: the end of the stream,
a read error, a protocol error (with the `ReadError`), closed by the core, a write error, the
time limit of a write, and the runtime is gone. "Closed by the core" covers `close` and a full
queue; the log line of `send` tells the two apart. The task never logs bytes of a frame: the
first frame of a plugin holds the token.

### Writers

```rust
#[derive(Clone, Default)]
pub struct Writers { /* Arc<Mutex<HashMap<ConnId, mpsc::Sender<Vec<u8>>>>> */ }
```

`Writers` implements `PluginSocket`. `send` uses `try_send`, which does not wait. `close` removes
the entry; dropping the sending end is the signal for the task. The lock is a `std::sync::Mutex`
that is held for one map operation and never across an `.await`. A poisoned lock is recovered, as
in the property store: the helper `locked` of `store.rs` takes the data of a lock whose holder
panicked, in place of an error. It becomes `pub(crate)`.

A private method `register(id)` makes the queue, puts the sending end in the table and gives the
receiving end to the task.

### The server and the accept loop

```rust
#[derive(Clone)]
pub struct SocketServer { /* inbound sender, Writers, counter */ }

impl SocketServer {
    pub fn new(inbound: mpsc::Sender<Input>) -> Self;
    pub fn writers(&self) -> Writers;
    async fn serve<S>(&self, stream: S);   // private
    pub async fn run(self, listener: TcpListener);
}
```

`run` accepts connections for ever and starts one task with `serve` for each; the server is
`Clone` so each task has its own copy. When `accept` gives an error, `run` logs it, waits 100 ms
and goes on. Such an error is about one connection, or about a lack of file descriptors; the wait
keeps the loop from spinning in the second case. No error ends the server, so `run` returns
nothing. The plan has `anyhow::Result<()>` there.

### Limits of one connection

| What | Limit |
| --- | --- |
| Bytes held by the reader | `MAX_FRAME + 32`, plus one read of 8 KiB |
| Frames that wait for the plugin | 64 in the queue and one in the write. The socket does not check their size: 65 x (`MAX_FRAME` + 7) bytes if the runtime gives no larger frame |
| Time for one write | 10 seconds |
| Time from a close to the end | 20 seconds, plus the time the runtime needs to take requests that were already read |

One more cost is outside these limits: a request of 1 MiB is parsed into JSON values, which can
take several times that size, and waits in the inbound channel.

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
one end and one place that sends `PluginDisconnected`. The costs, all accepted:

* The task does not write while it waits for the runtime to take a request. If the runtime is far
  behind, a healthy plugin can reach 64 waiting frames and lose its connection.
* The task does not read during a write. A plugin that sends much and reads nothing while the
  core writes to it makes both wait, and loses its connection at the time limit.

### Alternative D: Answer a bad frame with a failure response

A response echoes the action of the request, and a payload that is not a request has none. After
a framing error the position of the next frame is unknown, so the connection cannot go on. For a
JSON payload with a wrong shape it could go on. The design closes in both cases: one rule, and a
log line tells the operator the cause.

### Alternative E: The reader in `hera-proto`

The SDK for plugins (T13) needs the same work for responses and events. A reader that gives
payloads as text could serve both. It would be public API of `hera-proto`, and the project rules
ask for a Kani harness on codec code. T13 can move it when it has the second user.

### Alternative F: `tokio_util::codec::FramedRead`

The crate `tokio-util` has the usual tool for this: a `Decoder` over `frame_bounds`, the function
of `hera-proto` that finds the limits of a frame in a buffer, gives a stream
of frames. It would be a new dependency for about 30 lines of reader, and the reader here is
tested without I/O. If T13 wants one reader for the core and the SDK, it can choose again.

### Alternative G: No time limit for a write

Without it, a plugin that does not read keeps its connection, a task and up to 64 frames until
its TCP connection dies. That can be never. The two time limits are a few lines and two tests.

## Risks & Mitigations

* **Who can connect.** Anyone who can reach the port can open connections. Nothing limits their
  number, and a connection that sends nothing stays open. Each costs a task and a file descriptor,
  not more than the limits above in memory. *Mitigation*: the deployment puts the port on a
  network that only plugins reach; T16, the task for deployment, writes the manifests. A limit and a time limit for the
  first frame are in Future Improvements and in a new issue. That issue also gets a proposal
  from the review: a small size limit for the first frame, so a peer without the token cannot
  make the core hold and parse 1 MiB.
* **Requests after a close.** `close` does not stop requests that the task already read. The
  router keeps a connection in its state after it asked for a close, until `PluginDisconnected`.
  So a peer that sends a wrong `hello` and a correct one in the same piece is closed, and the
  router still handles the second `hello` and marks the connection authenticated. The peer gets
  nothing for it: its connection is gone from the table. No frame reaches it and no harm follows
  in the router as it is, but the rule "closed means ignored" belongs in the router.
  *Mitigation*: a new issue for the router. Not changed here.
* **The test on a real listener.** See Open Questions. All behavior of a connection is tested in
  memory. The listener test needs no network outside the machine and no fixed port. It cannot
  make `accept` fail, so the branch "log, wait, go on" of `run` has no test.
* **Memory of the outbound queue.** The bound is in frames, not bytes: 64 small events are a few
  KiB, 64 large responses are 64 MiB. *Mitigation*: accepted. T12 must give the socket no frame
  larger than `MAX_FRAME` plus its size digits; this task writes that under Task 12.
* **The last frame before a close can be lost.** The task closes the stream after the last write.
  If the plugin sent bytes that the core did not read, TCP can reset the connection, and the
  plugin can miss the last frame. *Mitigation*: accepted. The router sends no response together
  with a close today.
* **A slow plugin loses its connection.** 64 frames is a guess. A plugin that is slow for a short
  time during a burst of messages is disconnected and must connect again. *Mitigation*: the
  number is a constant in one place. `send` logs the full queue with the number of the
  connection.
* **Virtual time in tests.** The tests of the time limit use the paused clock of tokio
  (`start_paused`), which needs the feature `test-util` as a development dependency. No test of
  a connection waits in real time. The listener test is the exception (see Open Questions).
* **Rollout and rollback.** Nothing uses the socket until T12, so this change has no effect on a
  running bot.

## Additional Resources

* [Implementation plan](../superpowers/plans/2026-06-26-hera-core.md), headings "Task 10" and
  "Task 12".
* [SUPER-SPIRALS](../SUPER-SPIRALS.md): effects behind traits, logic without I/O.
* [CLAUDE.md](../../CLAUDE.md): the standing rules for each change.
* [Property store design](property-store.md): the design of T9, for the form.

## Future Improvements

* **Limits for hostile peers**: a maximum number of connections, and a time limit and a size
  limit for the first frame.
* **A queue bound in bytes**: in place of the bound in frames.
* **The reader in `hera-proto`**: when the SDK (T13) needs it.

--------------------------------------------------------------------------------

## Detailed Implementation Plan

The lint rules of the workspace deny `unwrap`, `expect`, `panic!`, `todo!` and `unimplemented!`.
Clippy runs on all targets, so this holds for tests too. The test module of `socket.rs` carries
`#[allow(clippy::unwrap_used)]`, as the other test modules do, so tests can use `unwrap` and
nothing else from that list. A test compares values with `assert_eq!`; that is why file 3 adds
`PartialEq` to `Input`. The helper that waits for an input uses `tokio::time::timeout` and
`unwrap`. `lib.rs` has
`#![deny(missing_docs)]`: each public item gets a `///` doc comment.

Work in these phases. Each ends with a build that passes and a commit.

1. Files 1 to 4. Check: `cargo test --all --all-features` passes as before.
2. File 5, the reader, and the line `pub mod socket;` of file 6: the tests of the reader first,
   with a `FrameReader` whose `next_request` always gives `None`. All ten cases fail, each on an
   assertion that expects a request or an error. Then write the reader. The tests pass.
3. File 5, `Writers`, `SocketServer::new`, `writers` and `serve`: the case of `Writers` and the
   connection cases first, with a `send` that does nothing and a `serve` that returns at once.
   The cases fail, except connection cases 6 and 9, which such a stub also satisfies. Then write
   the code. The tests pass.
4. File 5, `run` and the listener test. The test fails to compile without `run`; that is the
   expected failure.
5. The check of the tests from the Verification Plan.
6. The rest of file 6, and files 7 to 12. Check: the lint commands of the Verification Plan.

The title of the pull request is `feat(core): plugin socket server with bounded queues`.

### Target Files to Create/Modify

#### 1. `crates/hera-core/Cargo.toml` (Modify)

Add a section:

```toml
[dev-dependencies]
tokio = { workspace = true, features = ["test-util"] }
```

#### 2. `crates/hera-core/src/store.rs` (Modify)

Make `locked` `pub(crate)`. Change its doc comment so that it does not speak of the store only.

#### 3. `crates/hera-core/src/input.rs` (Modify)

Add `#[derive(Debug, PartialEq)]` to `Input` and `MatrixInput`, so tests can compare values. The
types inside them (`Request`, `String`, `Option<String>`, `u64`) have both.

#### 4. `crates/hera-core/src/traits.rs` (Modify)

Add the trait `PluginSocket` from the Technical Plan, with a doc comment on the trait and on each
method that states the rules of the section "The trait".

#### 5. `crates/hera-core/src/socket.rs` (Create)

Contents, in this order: the private constants `OUTBOUND_QUEUE` = 64, `WRITE_TIMEOUT` = 10
seconds, `READ_CHUNK` = 8192 and `MAX_BUFFERED` = `MAX_FRAME + 32`; `ReadError`; `FrameReader`;
`Writers`; `SocketServer`; the tests. The doc comments of `Writers` and `SocketServer` state the
numbers.

The loop of `serve`, as a sketch:

```rust
let (mut rd, mut wr) = tokio::io::split(stream);
let mut chunk = vec![0u8; READ_CHUNK];
let mut deadline: Option<Instant> = None;      // set when the connection is closing
let cause = 'conn: loop {
    if deadline.is_none() && rx.is_closed() {
        deadline = Some(Instant::now() + WRITE_TIMEOUT);
    }
    tokio::select! {
        read = rd.read(&mut chunk), if deadline.is_none() => match read {
            Ok(0) => break Cause::Eof,
            Err(_) => break Cause::ReadFailed,
            Ok(_) if rx.is_closed() => {}          // closed by now: drop the bytes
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
            Some(frame) => {
                let limit = deadline.unwrap_or_else(|| Instant::now() + WRITE_TIMEOUT);
                match timeout_at(limit, wr.write_all(&frame)).await {
                    Ok(Ok(())) => {}
                    Ok(Err(_)) => break Cause::WriteFailed,
                    Err(_) => break Cause::WriteTimeout,
                }
            }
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
8. A frame with a payload of exactly `MAX_FRAME` bytes, given in pieces of 8192 bytes, gives its
   request.
9. 2 MiB of line ends, in pieces, give `None` each time, and a frame after them is read.
10. Random pieces: 200 frames with random parameters are joined into one byte string and cut at
    random points (xorshift64, fixed seed). The requests equal the ones that went in.

Test of `Writers` (plain `#[test]`): `register(1)`, then 64 calls of `send(1, …)`; the receiving
end holds 64 frames. Call 65: the entry is gone, so the receiving end gives the 64 frames and
then its end, and `is_closed()` is true.

Tests of the connection (`#[tokio::test(start_paused = true)]`, on `tokio::io::duplex`). Each
test waits for an input with a helper that fails after one hour of virtual time, so a fault shows
as a failed test and not as a test that hangs.

1. A client connects: `PluginConnected(1)`. It writes a `hello` frame in two pieces:
   `PluginRequest(1, hello)`. It drops the stream: `PluginDisconnected(1)`. After that the channel
   holds nothing for the connection, and a `send(1, …)` does nothing.
2. Two clients get the numbers 1 and 2. A frame sent to 2 arrives at the second client only.
3. Two `send` calls: the client reads the bytes of both frames, in order.
4. In this order, with no wait between the first four steps: `send`, `send`, `close`, the client
   writes a `hello` frame. Then the client reads both frames and the end of the stream, and
   `PluginDisconnected` arrives with no `PluginRequest` before it. The case does this 50 times
   with a new connection each time, because without the rule "bytes read after a close are
   dropped" the result depends on which branch of the `select!` comes first.
5. A client writes `x{}`: it reads the end of the stream; `PluginDisconnected`.
6. `send` and `close` for a number that does not exist do nothing, and a second `close` does
   nothing.
7. A client that reads slowly, on a duplex stream of 64 bytes: the test calls `send` five times
   with a frame of 64 bytes, then `close`. The client reads 64 bytes each 9 seconds, the first
   time after 9 seconds, so each write alone stays under the limit, and all five would take 36
   seconds. `PluginDisconnected` arrives more than 0 and at most 2 x `WRITE_TIMEOUT` of virtual
   time after the close. The client does not get all five frames.
8. A client that keeps the stream open and never reads, on a duplex stream of 64 bytes, one
   `send` of 1 KiB: `PluginDisconnected` arrives after the time
   limit. The test reads the virtual clock before and after: the difference is `WRITE_TIMEOUT`.
9. The inbound channel is dropped by the test: `serve` returns.

The listener test (`#[tokio::test]`, real loopback, each wait within 10 seconds of real time): bind `127.0.0.1:0`, start `run`, connect a
`TcpStream`, write a `hello` frame, expect `PluginConnected` and `PluginRequest`, call `send` and
read the frame back, drop the client, expect `PluginDisconnected`.

#### 6. `crates/hera-core/src/lib.rs` (Modify)

Add `pub mod socket;` with a doc comment. Change the crate comment if it says the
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
"Task 12": the runtime uses the trait `PluginSocket` and not a shared map, adds the fake, and
gives the socket no frame larger than `MAX_FRAME` plus its size digits. In the coverage table at
the end of the plan, the fake socket moves from task 10 to task 12.

### Verification Plan

* **Compilation/Build**: `cargo build --all --all-features`
* **Unit Tests**: `cargo test --all --all-features`.
* **Check of the tests**: Do this once, by hand. Five changes, each undone before the next.
  1. Remove the `TooLong` check from the reader. Reader case 7 must fail.
  2. Replace the time limit of the write with a plain `write_all`. Connection case 8 must fail,
     by the one-hour limit of the helper. Case 7 fails too.
  3. Remove the shared time limit of a closing connection (leave `deadline` at `None`).
     Connection case 7 must fail.
  4. In `Writers::send`, ignore a full queue and keep the connection. The case of `Writers` must
     fail.
  5. Remove the rule that drops bytes read after a close. Connection case 4 must fail.
* **Static Analysis & Linting**: `cargo fmt --all -- --check`,
  `cargo clippy --all-targets --all-features -- -D warnings`,
  `RUSTDOCFLAGS="-D rustdoc::broken_intra_doc_links" cargo doc --no-deps --all-features`,
  `npx --yes markdownlint-cli@0.50.1 '**/*.md' --ignore target`
* **Formal verification**: None for this task. The project rule asks for proofs on the framing
  code of `hera-proto` and on the router. This task changes neither.

--------------------------------------------------------------------------------

Drafted with EGM.
