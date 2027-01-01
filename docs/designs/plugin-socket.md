# Plugin socket (T10)

* **Author:** Vetkat, drafted by Claude
* **Status:** In Review
* **Date:** 2027-01-01

--------------------------------------------------------------------------------

## Overview

Hera is a chat bot for Matrix. It has a core, which is one process, and plugins, which are
separate processes in any language. A plugin connects to the core over TCP. The two exchange
frames. A frame is a decimal size and then a JSON object of that many bytes. The JSON object is
the payload. The largest payload is `MAX_FRAME`, 1 MiB, a constant of the crate `hera-proto`. Line
ends (the bytes `\n` and `\r`) can stand in front of a frame; the decoder skips them. The first
request of a plugin is `hello`, with a secret token and the name of the plugin.

The part of the core that decides what to do with a request is the router. The router is pure: it
does no input or output. Its function `decide` takes one `Input` value and returns a list of
`Action` values. The router checks the token of a `hello`. A second part, the runtime (T12), will perform
the actions.

Nothing reads or writes a socket yet. This design adds the part that does: the socket. It accepts
connections, gives each a number (`ConnId`), turns the bytes that arrive into `Input` values for
the runtime, and writes the frames that the runtime gives it. A peer is whatever connects. It is
not always a plugin.

This is T10 of the [implementation plan](../superpowers/plans/2026-06-26-hera-core.md) (heading
"Task 10") and [issue #3](https://github.com/vetkat/hera-core/issues/3). The runtime that connects
the socket to the router is T12 and is not part of this design.

## The Problem

The plan gives the shape of the socket in a few lines and leaves these points open. The first
three decide how the bot behaves when a plugin is slow, faulty or hostile.

1. **A stream is not a list of frames.** TCP delivers bytes in pieces of any size. A piece is what
   one read returns. It can hold half a frame or five frames. The decoder `decode_frame` in
   [frame.rs](../../crates/hera-proto/src/frame.rs) answers "not complete yet" for the first part
   of a frame, and the caller must keep the bytes. The decoder answers "not complete yet" for ever
   to a peer that sends only digits, or only line ends
   ([issue #23](https://github.com/vetkat/hera-core/issues/23)). So a reader that keeps all bytes
   until a frame is complete grows without limit.
2. **A plugin that does not read.** The runtime is one loop. If that loop waits for a plugin to
   take a frame, one plugin that stops reading stops the bot for all plugins.
3. **Close.** The router asks for a close with `Action::CloseConnection`, for example after a
   wrong token. The router keeps its record of the connection until it gets
   `Input::PluginDisconnected`. So each connection must produce that input exactly once, also when
   the core itself closed it.
4. **Tests.** The project rule says that tests never use the real network. The test in the plan
   binds a TCP listener. Issue #3 asks for that test explicitly.

## Goals

* The runtime gets, for each connection: one `PluginConnected`, then each request in the order in
  which the plugin sent it, then one `PluginDisconnected`. Nothing for that connection comes after
  `PluginDisconnected`.
* Frames for one connection are written in the order in which the runtime gave them.
* The runtime never waits for a plugin. Giving a frame to the socket and closing a connection
  return at once.
* The memory that one connection can hold is bounded, whatever the peer sends or does not read,
  if the runtime gives no frame that is larger than the protocol allows.
* The socket ends the connection of a peer that breaks the protocol. The core does not panic on
  any input.
* All behavior of one connection is tested on in-memory streams.

## Non-Goals

* **The runtime.** Calling `decide` and performing the actions is T12.
* **A fake socket for the tests of the runtime.** T12 is its first user and adds it.
* **A limit on the number of connections, and a time limit and a size limit for the first
  frame.** See Risks.
* **TLS, and a Unix socket.** The listener is plain TCP, as in the plan.
* **A clean shutdown of the server.** The process ends, and frames that wait in a queue are lost.
* **Code changes to `hera-proto`.** The fix for the digits-only stream is in the reader of the
  socket. The other points of issue #23 stay open.
* **Changes to the logic of the router.** `Input` and `MatrixInput` get two derives for the tests.
  This work found one fault in how the core handles requests after a close. It is in Risks,
  under "Requests after a close".

## Open Questions

* **The test on a real listener.** Resolved on 2027-01-01: the maintainer asked to remove the
  exception. The first version of this design kept one test on `127.0.0.1:0`, because issue #3
  asks for it and nothing else ran `run`. Now the loop of `run` is in a private function,
  `accept_loop`, that takes any source of connections. Two tests drive it with in-memory streams
  and the paused clock: one for connections, one for an error of `accept`. `run` only joins a
  `TcpListener` to `accept_loop`, and no test calls `run`. Where this document names the listener
  test below, read these two tests.

## Critical User Journeys (CUJs)

### CUJ 1: A plugin connects and sends `hello`

* **Given**: the server runs, and no connection exists.
* **When**: a plugin connects and sends `40{"do":"hello","params":["token","ping"]}`. The bytes
  arrive in two pieces. Then the plugin closes its stream.
* **Then**: the runtime gets `PluginConnected(1)`, then `PluginRequest(1, hello)`, then
  `PluginDisconnected(1)`.
* **Covered by**: reader cases 1 to 3, connection case 1.

### CUJ 2: The runtime answers a plugin

* **Given**: connection 1 is open.
* **When**: the runtime calls `send(1, frame)` twice.
* **Then**: the plugin reads the bytes of the first frame and then the bytes of the second, with
  nothing between them.
* **Covered by**: connection case 3.

### CUJ 3: The router refuses a plugin

* **Given**: connection 1 is open, and its `hello` had a wrong token.
* **When**: the runtime calls `close(1)`.
* **Then**: the plugin sees the end of the stream. The runtime gets `PluginDisconnected(1)`.
  Bytes that the core reads after the close give no request.
* **Covered by**: connection case 4. The request before the close is connection case 1.

### CUJ 4: A peer sends bytes that are not a frame

* **Given**: the server runs.
* **When**: one peer sends `GET / HTTP/1.1`. A second peer sends digits for ever. A third sends a
  frame whose payload is JSON but not a request.
* **Then**: the socket ends each of the three connections; the second one after 33 digits. For
  each, the runtime gets `PluginConnected` and `PluginDisconnected`, and nothing
  between.
* **Covered by**: reader cases 5 to 7, connection case 5.

### CUJ 5: A plugin stops reading

* **Given**: connection 1 is open, and its plugin subscribed to all messages.
* **When**: the plugin stops reading, and messages keep coming.
* **Then**: `send` still returns at once, so the bot keeps working for all other plugins. The
  connection ends in one of two ways. If the write of one frame takes more than 10 seconds, the
  socket ends the connection. If the runtime gives a frame while 256 wait in the queue, the socket
  drops that frame and closes the connection. The connection then ends at once, or later in two
  cases: a write in progress can take up to 10 seconds, and the task can wait for the runtime to
  take requests that it already read (see Limits of one connection).
* **Covered by**: connection cases 6 and 9, and the cases of `Writers`. That other plugins are
  not held up follows from `send` not waiting, and has no test of its own.

### Tests outside the CUJs

Reader cases 4 and 8 to 10, connection cases 2, 7 and 8, case 2 of `Writers`, and the listener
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

The new module `socket.rs` has four parts: a reader without I/O, the table of connections
(`Writers`), the connection task, and the accept loop. The trait `PluginSocket` in `traits.rs` is what the runtime will see.

### The trait

```rust
pub trait PluginSocket: Send + Sync {
    fn send(&self, conn: ConnId, frame: Vec<u8>);
    fn close(&self, conn: ConnId);
}
```

Both methods return at once and return no error:

* `send` puts the frame in the queue of the connection. If the connection does not exist, nothing
  happens: the connection has ended or is closing, and its `PluginDisconnected` has come or will
  come. If the queue is full, `send` drops the frame, logs that, and closes the connection, as
  `close` does.
* `close` removes the connection from the table of connections (see Writers). The connection
  then ends: the task drops the frames that are in the queue, and drops bytes that it reads
  after the close. It still gives the runtime the requests that it read before (see Risks). A
  second `close`, or a `close` of a connection that does not exist, does nothing.

The methods are not `async`, because they never wait. The trait has no error type, because the
runtime could do nothing with an error other than log it, and the implementation logs.

### The reader

`FrameReader` is private to `socket.rs`. It holds the bytes that arrived and are not used yet. It
does no I/O, so its tests are plain function calls.

```rust
struct FrameReader { buf: Vec<u8> }

#[derive(Debug, PartialEq, thiserror::Error)]
enum ReadError {
    #[error("bad frame: {0}")]
    Frame(#[from] FrameError),   // the decoder refused the bytes
    #[error("the payload is not a request")]
    Json,
    #[error("no size and no payload after 32 bytes")]
    NoFrame,
}

impl FrameReader {
    fn extend(&mut self, bytes: &[u8]);
    fn next_request(&mut self) -> Result<Option<Request>, ReadError>;
}
```

`extend` appends the bytes. `next_request` gives the next complete request, or `None` when the
buffer holds no complete frame. The caller calls it until it gives `None` or an error.

* `next_request` runs `frame_bounds` on the buffer. That is the function of `hera-proto` that
  finds where the payload of a frame starts and stops; `decode_frame` is a wrapper around it that
  copies the payload into text. `next_request` reads the request from the bytes of the payload
  with `serde_json::from_slice`, without that copy, and removes the bytes of the frame from the
  front.
* A payload that `serde_json` cannot read as a `Request` gives `Json`. That includes a payload
  that is not UTF-8. `next_request` gives the requests that stand before it in the buffer first.
* When the decoder answers "not complete yet", `next_request` removes the line ends at the front.
  The decoder skips line ends before a frame, so this changes no result. A plugin can then send a
  line end from time to time, to keep its connection alive, and does not fill the buffer.
* *Changed on 2027-01-01 by the [protocol hardening](protocol-hardening.md): the codec now
  refuses a size of more than 7 digits, so the rule of this bullet, `MAX_PREFIX` and `NoFrame`
  are gone, and the reader holds at most 7 + `MAX_FRAME` bytes and one read.*
  Then, if the buffer holds more than `MAX_PREFIX` = 32 bytes and none of the first 33 is `{`, it
  gives `NoFrame`. The size of a frame has at most 7 digits; the 32 leaves room for zeros in
  front. This ends the digits-only stream of issue #23 after 33 bytes. Once the `{` is there, the
  decoder knows the size and refuses one over `MAX_FRAME`, so the buffer never holds more than
  32 + `MAX_FRAME` bytes and one read.
* After an error the caller does not use the reader again.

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
2. Make the queue for outbound frames: a bounded channel of `OUTBOUND_QUEUE` = 256 frames. Put
   the sending end in the table of `Writers`, under the number.
3. Send `PluginConnected(id)` to the runtime.
4. Loop, with `tokio::select!`, waiting for one of two things:
   * **Bytes arrive.** Give them to the reader and send a `PluginRequest` for each request. The
     end of the stream, an I/O error of the read, or a protocol error (a `ReadError`) ends the
     loop.
   * **A frame is in the queue.** Write it, within `WRITE_TIMEOUT` = 10 seconds for the whole
     frame. A write error or the time limit ends the loop.

   The task reads and writes on the one stream in turn, never both at once, so it does not split
   the stream.

   Each time one of the two happens, the task first checks whether the sending end of the queue
   is gone (`rx.is_closed()`). If it is, the core closed the connection: the task drops the bytes
   or the frame, and the loop ends. So a connection ends at once after a close, with two
   exceptions. A write in progress can take up to `WRITE_TIMEOUT`. And the task can be waiting
   for the runtime to take requests that it already read.

   The `select!` is not `biased`: when bytes and a frame are both ready, either can come first.
5. Remove the number from the table (`Writers::close`), and drop the stream. That closes the
   stream for the peer.
6. Send `PluginDisconnected(id)` to the runtime.

The order of steps 2 and 3 matters: when the runtime sees `PluginConnected`, it can already send.
Step 6 is the last thing the task does, so nothing follows it.

The inbound channel to the runtime is bounded. When it is full, the task waits. It then reads no
more bytes, so the plugin waits too. This is the intended behavior: a plugin cannot send faster
than the runtime works. While the task waits there, it writes no frames. The runtime never waits
for the socket, so the two cannot block each other.

If the runtime is gone (the inbound channel is closed), a send to it fails. In step 3 the task
then goes to step 5 and returns. In step 4 the loop ends. In step 6 the failure is ignored. A
connection that is silent does not notice that the runtime is gone; a clean shutdown is not a
goal.

The task logs with `tracing`, which is a dependency that nothing used until now: a connect and a
disconnect at level `info`, a full queue and an error of `accept` at level `warn`. The line of a
disconnect has its cause. The causes are: the end of the stream, a read error (with its
`io::ErrorKind`), a protocol error (with the `ReadError`), closed by the core, a write error (with
its `io::ErrorKind`), the time limit of a write, and the runtime is gone. `Cause` implements
`Display`, and the log line uses that. "Closed by the core" covers `close` and a full
queue; the log line of `send` tells the two apart. The task never logs bytes of a frame: the
first frame of a plugin holds the token.

### Writers

```rust
#[derive(Clone, Default)]
pub struct Writers { /* Arc<Mutex<Table>> */ }
type Table = HashMap<ConnId, mpsc::Sender<Vec<u8>>>;
```

`Writers` implements `PluginSocket`. `send` uses `try_send`, which does not wait. `close` removes
the entry; dropping the sending end is the signal for the task. The lock is a `std::sync::Mutex`
that is held for one map operation and never across an `.await`. A poisoned lock is recovered, as
in the property store. The helper `locked` of `store.rs` does this: it takes the data of a lock
whose holder panicked and returns no error. This design makes `locked` `pub(crate)`.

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
`Clone` so each task has its own copy. When `accept` gives an error, `run`
logs it, waits 100 ms and goes on. Such an error is about one connection, or about a lack of file
descriptors; the wait keeps the loop from using a full processor core in the second case. No
error ends the server, so `run` never returns and has no result type. The plan has
`anyhow::Result<()>` there.

### Limits of one connection

| What | Limit |
| --- | --- |
| Bytes held by the reader | 32 + `MAX_FRAME`, plus one read of 8 KiB. The buffer can keep about twice that as capacity. |
| Frames that wait for the plugin | 256 in the queue and one in the write. The socket does not check the size of a frame. The total is at most 257 x (`MAX_FRAME` + 7) bytes, if the runtime gives no frame larger than `MAX_FRAME` + 7 bytes. |
| Time to write one frame | 10 seconds. A plugin must take a frame of 1 MiB at about 103 KiB per second or faster. |
| Time from a close to the end | 10 seconds if a write is in progress, plus the time the runtime needs to take requests that were already read |

One more cost is outside these limits: a request of 1 MiB is parsed into JSON values, which can
take several times that size, and waits in the inbound channel.

## Alternatives Considered

### Alternative A: The shared map of the plan, with no trait

The plan gives the runtime an `Arc<Mutex<HashMap<ConnId, Sender>>>` and lets it look up the
sender.

* **Pros**: No trait. It is the shape in the plan.
* **Cons**: The runtime decides what a full queue means, and each test of the runtime needs real
  channels.
* **Reason for Rejection**: With the trait, the rule for a full queue is in one place and is
  tested here, and T12 can test with a fake that records calls. The project rules name
  `PluginSocket` as one of the three effect traits.

### Alternative B: `send` waits when the queue is full

* **Pros**: No frame is dropped and no connection is closed.
* **Cons**: This is problem 2: one plugin stops the loop.
* **Reason for Rejection**: The runtime must never wait for a plugin. Two other ways out were
  also refused. A queue without a bound moves the problem to memory. Dropping a frame and keeping
  the connection gives the plugin a stream with a hole, which it cannot detect.

### Alternative C: Two tasks for each connection, one to read and one to write

The plan does this.

* **Pros**: A write does not stop the reading, and a full inbound channel does not stop the
  writing.
* **Cons**: Each of the two tasks must tell the other when it stops, and `PluginDisconnected`
  must still come after the last request.
* **Reason for Rejection**: One task that waits for bytes and for frames stops in one place, and
  sends `PluginDisconnected` there. Its costs are in Risks, under "One task for each connection".

### Alternative D: Answer a bad frame with a failure response

* **Pros**: The author of a plugin sees the fault in the plugin, not only in the log of the core.
* **Cons**: A response echoes the action of the request, and a payload that is not a request has
  none. After a framing error the position of the next frame is unknown, so the connection cannot
  go on.
* **Reason for Rejection**: For a JSON payload with a wrong shape the connection could go on, but
  the design ends the connection in both cases. That is one rule, and a log line tells the
  operator the cause.

### Alternative E: The reader in `hera-proto`

* **Pros**: The SDK for plugins (T13) needs the same work for responses and events. A reader that
  gives payloads as text could serve both.
* **Cons**: It would be public API of `hera-proto`, and the project rules ask for a Kani harness
  on codec code.
* **Reason for Rejection**: No second user exists yet. T13 can move the reader there, when the
  SDK is its second user.

### Alternative F: `tokio_util::codec::FramedRead`

The crate `tokio-util` has the usual tool for this, `FramedRead`. It needs a `Decoder`. That
decoder would call `frame_bounds`, the function of `hera-proto` that finds where a frame starts
and stops in a buffer. `FramedRead` then gives a stream of frames.

* **Pros**: A known tool, with the buffer handling done.
* **Cons**: A new dependency for about 30 lines of reader.
* **Reason for Rejection**: The reader here is small and is tested without I/O. If T13 wants one
  reader for the core and the SDK, T13 can decide again.

### Alternative G: No time limit for a write

* **Pros**: Less code, and no clock in the tests.
* **Cons**: A task that waits in a write does not see a close. A plugin that does not read then
  keeps its connection and a task until its TCP connection dies. That can be never, and then
  `PluginDisconnected` never comes.
* **Reason for Rejection**: The time limit is one line and one test.

### Alternative H: `close` writes the frames in the queue first

* **Pros**: A later "failure response, then close" would reach the plugin.
* **Cons**: A plugin that reads slowly keeps a closed connection open, so the writes after a
  close need a second time limit, with its own state and tests.
* **Reason for Rejection**: Nothing needs it. The router returns no frame for a connection
  together with its `CloseConnection`, except when a frame cannot be encoded, and after a full
  queue the plugin is behind in any case. A
  later task can add it inside `socket.rs`; the trait does not change.

## Risks & Mitigations

* **Who can connect.** Anyone who can reach the port can open connections. Nothing limits their
  number, and a connection that sends nothing stays open. Each connection costs a task, a file
  descriptor, and memory up to the limits in "Limits of one connection". A peer without the token can make the core hold
  and parse a frame of 1 MiB. *Mitigation*: the deployment puts the port on a network that only
  plugins reach. The plan has that rule under Task 16, the task for deployment; T10 adds the
  reason there. [Issue #31](https://github.com/vetkat/hera-core/issues/31) holds a
  limit on the number of connections, and a time limit and a size limit for the first frame.
  *Built on 2027-01-01: 64 connections, 10 seconds and 4096 bytes. See the
  [protocol hardening](protocol-hardening.md).*
* **Requests after a close.** *Decided on 2027-01-01 by the
  [protocol hardening](protocol-hardening.md): the router forgets a connection when it asks for
  its close, and handles nothing of it after that. The text below is the state before.*
  `close` does not stop requests that the task already read. The
  router keeps a connection in its state after it asked for a close, until `PluginDisconnected`.
  That can take 10 seconds or more. In that time the router still handles requests of the
  connection that were already read, and still sends events and commands to it, which the socket
  drops. For example, a peer sends a wrong `hello` and a correct one, and both arrive in one
  read. The core closes the connection, and the router still handles the second `hello` and marks
  the connection authenticated. The peer gets no frame, because its connection is gone from the
  table. A plugin that has the token can still post a message while the core closes its
  connection. A user who calls a command of that plugin in that time gets no answer. The peer needs the token in each case that
  has an effect. *Mitigation*: the rule "closed means ignored" belongs in the router or the
  runtime. [Issue #32](https://github.com/vetkat/hera-core/issues/32) decides which, and T10
  adds a note under Task 12.
* **One task for each connection.** Two costs, both accepted. The task does not write while it
  waits for the runtime to take a request. And the task does not read during a write: a plugin
  that sends much and reads nothing while the core writes to it makes both wait, and loses its
  connection at the time limit.
* **A healthy plugin can lose its connection in a burst.** The runtime can handle many inputs
  before the connection task gets a turn, for example after a restart, when Matrix delivers the
  messages that were missed. Each message can give two frames for one plugin. When 256 frames
  wait, the plugin loses its connection though it reads at once. This follows from how tokio
  schedules tasks; it was not measured. *Mitigation*: the queue holds 256 frames, and T12 gets a
  test to write: a burst of 500 messages to a plugin that reads, and no disconnect. If that test
  fails, T12 gives other tasks a turn after each input (`tokio::task::yield_now`) or raises the
  constant. T10 adds that under Task 12.
* **Memory of the outbound queue.** The bound is in frames, not bytes: 256 small events are a few
  KiB, 256 frames of the largest size are 256 MiB. *Mitigation*: accepted. Events are small; only
  a response can be large, and a plugin gets one response for each request. T12 must give the
  socket no frame larger than `MAX_FRAME` plus its size digits; T10 adds that rule to the plan
  under Task 12. Issue #31 holds the bound in bytes.
* **No test on a real listener.** See Open Questions. All behavior of a connection and of the
  accept loop is tested in memory, with the branch "log, wait, go on". The one line that joins a
  `TcpListener` to the loop has no test until T14, whose test of the full loop uses a real
  socket.
* **Frames before a close are lost.** `close` drops the queue, and TCP can reset a connection
  that is closed with unread bytes. So a plugin cannot count on a frame that the core gave just
  before a close. *Mitigation*: accepted, see Alternative H.
* **Virtual time in tests.** The connection cases use the paused clock of tokio
  (`start_paused`), which needs the feature `test-util` as a development dependency. No test of
  a connection waits in real time.
* **Rollout and rollback.** Nothing uses the socket until T12, so this change has no effect on a
  running bot.

## Additional Resources

* [Implementation plan](../superpowers/plans/2026-06-26-hera-core.md), headings "Task 10", "Task
  12" and "Task 16".
* [SUPER-SPIRALS](../SUPER-SPIRALS.md): effects behind traits, logic without I/O.
* [CLAUDE.md](../../CLAUDE.md): the standing rules for each change.
* [Property store design](property-store.md): the design of T9, the model for the form of this
  document.

## Future Improvements

* **Limits for hostile peers**: a maximum number of connections, and a time limit and a size
  limit for the first frame (issue #31).
* **A queue bound in bytes**: in place of the bound in frames (issue #31).
* **The reader in `hera-proto`**: when the SDK (T13) needs it.
* **`TCP_NODELAY`**: if the full loop of T14 shows that small frames wait for each other.

--------------------------------------------------------------------------------

## Detailed Implementation Plan

The lint rules of the workspace deny `unwrap`, `expect`, `panic!`, `todo!` and `unimplemented!`.
Clippy runs on all targets, so this holds for tests too. The test module of `socket.rs` carries
`#[allow(clippy::unwrap_used)]`, as the test module of `store.rs` does, so tests can use `unwrap` and
nothing else from that list. A test compares values with `assert_eq!`; that is why file 3 adds
`PartialEq` to `Input`. The helper that waits for an input uses `tokio::time::timeout` and
`unwrap`. `lib.rs` has `#![deny(missing_docs)]`: each public item gets a `///` doc comment.

Work in these phases. Each ends with a build that passes and a commit. Until phase 5 the build
gives `dead_code` warnings for items that only tests use; the lint commands run in phase 7.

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

### Target Files to Create/Modify

#### 1. `crates/hera-core/Cargo.toml` (Modify)

* **Scope**: the development dependencies of the crate.
* **Proposed Changes**: add a section:

```toml
[dev-dependencies]
tokio = { workspace = true, features = ["test-util"] }
```

`Cargo.lock` does not change: the feature adds no package.

#### 2. `crates/hera-core/src/store.rs` (Modify)

* **Scope**: the helper `locked`.
* **Proposed Changes**: make it `pub(crate)`. Change its doc comment so that it does not speak
  of the store only.

#### 3. `crates/hera-core/src/input.rs` (Modify)

* **Scope**: `Input` and `MatrixInput`.
* **Proposed Changes**: add `#[derive(Debug, PartialEq)]` to both, so tests can compare values.
  The types inside them (`Request`, `String`, `Option<String>`, `u64`) have both.

#### 4. `crates/hera-core/src/traits.rs` (Modify)

* **Scope**: the effect traits.
* **Proposed Changes**: add the trait `PluginSocket` from the Technical Plan, with a doc comment
  on the trait and on each method that states the rules of the section "The trait".

#### 5. `crates/hera-core/src/socket.rs` (Create)

* **Scope**: the socket.
* **Proposed Changes**: contents, in this order: the private constants `OUTBOUND_QUEUE` = 256,
  `WRITE_TIMEOUT` = 10 seconds, `READ_CHUNK` = 8192 and `MAX_PREFIX` = 32; `ReadError`;
  `FrameReader`; `Writers`; the private enum `Cause` with the seven causes of the section "The
  connection task", with `Debug` and `Display`; `SocketServer`; the tests. The doc comments of
  `Writers` and `SocketServer` state the limits: 256 frames, 10 seconds, and 32 + `MAX_FRAME`
  bytes.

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

`stream.read` and `rx.recv` can be dropped by `select!` without loss of data (both are
cancellation-safe in tokio). `select!` drops the future of the read before it runs a handler, so
the handler can use the stream.

**Reader cases** (plain `#[test]`):

1. One frame gives one request and then `None`.
2. A frame given one byte at a time gives `None` until the last byte, then the request.
3. Two frames in one piece give two requests, in order.
4. Line ends before and between frames change nothing.
5. `x{}` gives `ReadError::Frame`, and so does `1048577{`, a size over `MAX_FRAME`.
6. A frame with the payload `{"x":1}`, which has no action, gives `ReadError::Json`. A correct
   frame in front of it in the same piece is given first.
7. Digits only: 32 digits give `None`. One more digit gives `NoFrame`.
8. A frame with a payload of exactly `MAX_FRAME` bytes, given in pieces of 8192 bytes, gives its
   request.
9. 2 MiB of line ends, in pieces, give `None` each time, and a frame after them is read.
10. Random pieces: 200 frames with random parameters (text and whole numbers) are joined into one
    byte string and cut at random points. The requests equal the ones that went in. The generator
    is xorshift64 with a fixed seed, a copy of the eight lines in the tests of `store.rs`.

The tests build a frame with `encode_frame(&serde_json::to_string(&request))`; `Request` can be
serialized.

**The cases of `Writers`** (plain `#[test]`):

1. `register(1)`, then 256 calls of `send(1, …)`; the receiving end holds 256 frames. After call
   257 the entry is gone: `is_closed()` of the receiving end is true, and `blocking_recv` gives
   the 256 frames and then `None`. (The connection task would drop these frames.)
2. After `send(9, …)` and `close(9)`, for a connection that does not exist, the table is empty.
   After `register(1)`, `close(1)` and `close(1)`, the table is empty and `is_closed()` of the
   receiving end is true.

**Connection cases** (`#[tokio::test(start_paused = true)]`, on `tokio::io::duplex`). A case
starts `serve` with `tokio::spawn` on a copy of the server and keeps the `JoinHandle`. Unless a
case says otherwise, the duplex stream has a buffer of 64 KiB and the inbound channel has room
for 16 inputs. Each wait for an input, for a `serve` task to return, and for a client to read,
goes through a helper that fails after one hour of virtual time. So a fault shows as a failed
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
8. The runtime is gone: the test drops the receiving end of the inbound channel before `serve`
   starts, and keeps the client end open. `serve` returns, and the table is empty.
   A second round drops it after `PluginConnected`; the client then writes a frame, and `serve`
   returns.
9. A full queue ends the connection. A client never reads. The test calls `send` 257 times with
   no wait. `PluginDisconnected` arrives with the virtual clock unchanged, and the table is
   empty.

**The listener test** (`#[tokio::test]`, real loopback, each wait within 10 seconds of real
time; these 10 seconds are a limit of the test, not `WRITE_TIMEOUT`): bind `127.0.0.1:0`, start
`run`, connect a `TcpStream`, write a `hello` frame, expect `PluginConnected` and
`PluginRequest`, call `send` and read the frame back, drop the client, expect
`PluginDisconnected`.

#### 6. `crates/hera-core/src/lib.rs` (Modify)

* **Scope**: the module list and the crate comment.
* **Proposed Changes**: add `pub mod socket;` with a doc comment. The crate comment needs no
  change if it only names the parts.

#### 7. `crates/hera-core/src/README.md` (Modify)

* **Scope**: all five sections.
* **Proposed Changes**: the Overview says that the socket exists and that nothing connects it to
  the router yet. The sentence "The runtime, the socket server and the Matrix transport are not
  in this directory yet" loses the socket server, and the next sentence says T11 and T12.
  Interface gets `pub mod socket` in the line of `lib.rs`, `socket.rs` and `PluginSocket`.
  Invariants gets the order of the inputs of one connection, the limits from the section "Limits
  of one connection", and the rule that no frame bytes are logged. Its paragraph "Known limits"
  gets the accepted risks from Risks, with issues #31 and #32. Side Effects gets the TCP
  listener, the tasks and the log lines; the socket is the first code that logs. Verification
  names the listener test as the one test on the loopback interface.

#### 8. `crates/hera-core/README.md` (Modify)

* **Scope**: the Overview sentence "For now it holds the router … and the property store", and
  the line on `src`.
* **Proposed Changes**: add the socket to both.

#### 9. `crates/README.md` (Modify)

* **Scope**: the line on `hera-core`.
* **Proposed Changes**: it names the socket.

#### 10. `README.md` (Modify)

* **Scope**: the sentence near "not written yet" that lists T10 to T16; the line "`hera-core`
  (router)"; under Global Invariants, "The property store is the one part of `crates/` that
  does I/O"; Global Side Effects.
* **Proposed Changes**: the list starts at T11. The socket is named with the router. The socket
  does I/O too. Global Side Effects gets the TCP listener, which nothing starts until T12.

#### 11. `crates/hera-proto/src/README.md` (Modify)

* **Scope**: Known limits, the digits-only point.
* **Proposed Changes**: add that the socket of `hera-core` bounds its buffer.

#### 12. `CHANGELOG.md` (Modify)

* **Scope**: Unreleased, Added.
* **Proposed Changes**: the plugin socket server, with its limits.

#### 13. `ROADMAP.md` (Modify)

* **Scope**: the line of T10.
* **Proposed Changes**: tick it.

#### 14. `docs/superpowers/plans/2026-06-26-hera-core.md` (Modify)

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

### Verification Plan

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
  `hera-proto` and on the router. T10 changes the logic of neither; it adds two derives to
  `Input` and `MatrixInput`.

--------------------------------------------------------------------------------

Drafted with EGM.
