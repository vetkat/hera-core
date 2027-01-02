# hera-rs

The plugin SDK of Hera for Rust. A plugin is a separate program that connects to the core over
TCP. This crate does the wire protocol for it: the frames, the JSON and the order of the
parameters. The design is [`docs/designs/plugin-sdk.md`](../../docs/designs/plugin-sdk.md). The
crate text in `src/lib.rs` has an example plugin.

## Interface

- `Hello::new(token, plugin_id, version)`: the first request of a connection. Its `Debug` text
  hides the token.
- `connect(addr, &hello)`: opens a TCP connection, sends the hello and gives a
  `Plugin<TcpStream>`. It tries once.
- `Plugin::handshake(stream, &hello)`: the same on any stream. The tests use it with streams in
  memory.
- `Plugin`: one method for each request. `subscribe`, `unsubscribe`, `register_command`,
  `message`, `message_formatted`, `reply`, `react`, `redact`, `rooms`, `is_admin`, `members`,
  `config`, `property_get`, `property_set`, `property_delete` and `property_keys`.
- `Plugin::request(action, params)`: sends any request by name and gives the response.
- `Plugin::next_event()`: the next event as a `PluginEvent`.
- `PluginEvent`: `Message`, `Command`, `Reaction`, `Redaction`, `Connect`, `Disconnect`, and
  `Other` for an event that the crate does not know.
- `Connector::new(addr, hello)`, `connect()` and `reconnect(old)`: connects until a hello
  succeeds, with a wait that grows.
- `Error`, with `is_busy()` and `is_fatal()`.
- `retry_delay(failures)`: the wait before the next try.
- `MAX_PENDING_BYTES`: the limit for the events that wait in a client.

## Files

- `wire.rs`: the requests, the readers of the responses, and `Inbox`, which turns bytes into
  responses and events. No I/O.
- `event.rs`: `PluginEvent`. No I/O.
- `backoff.rs`: `retry_delay`, with its Kani harness. No I/O.
- `error.rs`: `Error`.
- `client.rs`: `Hello` and `Plugin`.
- `connect.rs`: `connect` and `Connector`.
- `testing.rs`: a scripted core for the tests.

## Invariants

- A client sends one request and reads its response before it sends the next one.
- An event that arrives before a response waits in a queue. `next_event` gives the events in
  the order in which the core sent them.
- A client is not usable from the moment before it writes a request until the complete response
  arrived. So a call that fails on the connection, or that the plugin cancels, ends the client.
  Each later request returns `Error::Unusable`. The client never gives a response to the wrong
  request.
- `next_event` loses nothing when the plugin cancels it.
- The events in the queue hold at most 16 MiB of JSON text. Past that a request fails with
  `Error::Overrun`.
- `Connector::reconnect` drops the old client before it opens a new connection. The core
  refuses a second connection of a plugin id.
- The wait of a `Connector` is zero for the first try, at least 1 second after a failure, and
  at most 60 seconds. Kani proves the function `retry_delay`.
- No input of the core makes the crate panic. The workspace lints forbid `unwrap`, `expect` and
  `panic` outside the tests.

## Side effects

- `connect` and `Connector` open TCP connections and start TCP keepalive on them.
- A `Connector` logs a `tracing` warning for each failed try.
- The crate reads no file and no environment variable.

## Verification

- Run: `cargo test -p hera-rs`
- Run: `cargo test -p hera-core sdk_tests`. It runs the SDK against the real socket server and
  the real runtime loop, with streams in memory.
- Run: `cargo kani -p hera-rs`
