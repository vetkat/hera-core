# `hera-plugin-ping`: the reference plugin and the test of the full loop

* **Author:** Vetkat, drafted by Claude
* **Status:** Accepted
* **Date:** 2027-01-02

--------------------------------------------------------------------------------

## Overview

The release 0.1.0 has one goal: a plugin answers `!ping` with `pong` in a Matrix room. This
design is task T14 of the [implementation plan](../superpowers/plans/2026-06-26-hera-core.md).
It adds the crate `hera-plugin-ping`, a plugin of about one page that uses the SDK
[`hera-rs`](plugin-sdk.md). It also adds the test of the full loop. In that test a Matrix
message goes through the router to the plugin, and the reply of the plugin goes back to the
homeserver.

The plugin has two jobs. It shows that the parts of the core work as one program. It is also
the example that an author of a plugin copies.

### Terms

* **Core**: the daemon `hera`.
* **SDK**: the crate `hera-rs`. [Its design](plugin-sdk.md) has the details. This design
  uses four parts of it:
  * `connect(addr, &hello)` opens a connection, sends the hello and gives a `Plugin`. It
    tries once.
  * A `Plugin` is one connection to the core after a good hello. This design calls it the
    client.
  * `Connector::new(addr, hello)` makes a `Connector`. Its `reconnect(old)` drops the old
    client and tries until a hello succeeds. It waits 1 second after the first failure and
    doubles the wait up to 60 seconds. It returns no error.
  * `Error::is_fatal()` is true for an error after which the client is not usable: a read or
    write error, a closed connection, a protocol error. It is false for a failure response
    of the core, such as `busy`.
* **Supervisor**: the program that starts the plugin and starts it again after it exits, such
  as systemd or Kubernetes.
* **Full loop**: the path of one command. The homeserver gives a message to the core. The
  router of the core makes a `COMMAND` event for the plugin. The plugin sends a `reply`
  request. The core sends the reply to the homeserver.
* **`FakeMatrix`**, **`MemStore`**: the fakes of the core for the homeserver and for the
  property store. The tests of the core use them.

## The Problem

The plan for T14 is short, and three points of it do not fit the code of today:

1. **The place of the test.** The plan puts the test in `crates/hera-core/tests/`. A test
   there sees only the public API of `hera-core`. The public way to serve a plugin is
   `SocketServer::run`, which needs a real TCP listener, and the tests of this project use no
   real network. The function that serves a connection from memory,
   `SocketServer::accept_loop`, is visible only inside the crate.
2. **The plugin must be a library too.** The test must run the code of the plugin on a stream
   in memory. A binary with all its code in `main` cannot do that.
3. **The subscription.** The plan lets the plugin subscribe to `COMMAND`. The router sends a
   command to the plugin that registered it, with no subscription. So the plugin does not
   subscribe.

The plan also leaves open how the plugin gets the token and the address of the core, and what
it does when the connection ends.

## Goals

* A user writes `!ping` in a room of the bot, and the plugin answers `pong` as a reply to
  that message.
* A test shows the full loop with the real socket server, the real runtime loop, the real SDK
  and the real code of the plugin. Only the homeserver and the property store are fakes.
* The plugin reads its configuration from the environment, as the core does.
* The plugin connects again after the connection ended, and registers its command again.
* The code is short enough to read in one sitting, and each part of it is a pattern that
  another plugin can copy.
* The tests use no real network and no real clock.

## Non-Goals

* **A container image and deploy manifests.** They are T16.
* **A run against a real homeserver.** T16 adds a CI job with a throwaway homeserver.
* **More commands.** The plugin has one command.
* **A framework for plugins.** The SDK is the library. This crate is an example.

## Open Questions

None.

## Critical User Journeys (CUJs)

### CUJ 1: A user pings the bot

Ravi writes `!ping` in a room of the bot. The plugin gets the command with the room and the id
of the message. It sends a reply with the text `pong`. Ravi sees `pong` as a reply to his
message.

### CUJ 2: The core starts again

An operator starts the core again. The connection of the plugin ends. The plugin logs that.
The `Connector` of the SDK then tries again, with its growing wait, until the core is up.

The plugin registers `ping` again. Ravi writes `!ping` and gets `pong`. The operator did not
touch the plugin.

### CUJ 3: The token is wrong

An operator starts the plugin with a wrong token. The core refuses the hello. The plugin logs
the error and exits with code 1. The SDK writes the text of that error. The text lists the
possible causes: a wrong token, a plugin id that is in use, or a core with 64 connections.
The operator sees it at once.

The plugin exits in the same way when it starts before the core, and when an older copy of
it still holds the id `ping`. The supervisor starts it again.

### CUJ 4: The homeserver is slow

Ravi writes `!ping` while 64 sends wait in the core. That is the limit of the queue of sends
of the core ([runtime design](runtime.md)), and with a homeserver that does not answer a
send can wait for minutes. The core answers the `reply` request
with `busy`. The plugin logs a warning and does not send again: a `pong` that comes a minute
late helps nobody. The plugin keeps its connection and answers the next `!ping`.

## Technical Plan (Architecture)

### The crate

`crates/hera-plugin-ping` is a new member of the workspace, with a library and a binary of the
same name. It depends on `hera-rs`, `tokio`, `tracing`, `tracing-subscriber` and `thiserror`.
It does not depend on `hera-core`. Its tests also use `hera-proto`, `serde_json` and the
feature `test-util` of `tokio`.

```mermaid
flowchart LR
    M[main.rs: environment, signals, connect] --> S[serve: one connection]
    S -- event --> A[answer: pure]
    A -- reply or nothing --> S
    S <-- SDK --> K[core]
```

### The library

The library has three parts.

**`answer(&PluginEvent) -> Option<Reply>`** is pure. `Reply` holds a room, an event id and a
body. For a `Command` event with the keyword `ping` it gives the room and the event id of the
command and the body `pong`. For each other event it gives `None`. The arguments of the
command do not change the answer.

**`serve(&mut Plugin<S>) -> Result<(), Error>`** works on one connection until it ends. `S` is
any stream, so the test gives it a stream in memory.

1. Register the command `ping` with the default options: each user, each room of the bot. If
   the registration fails, return the error, also when it is a failure response of the core.
   A plugin with no command has no work.
2. Take the next event. Give it to `answer`.
3. For a `Reply`, send the `reply` request.
4. If the `reply` request fails and `is_fatal()` is false, log a warning and go to step 2.
   This covers `busy` and each other failure response of the core. A comment at this line
   says that the plugin drops the reply on purpose.
5. If `next_event` or the `reply` request returns an error for which `is_fatal()` is true,
   return that error.

The function returns only with an error, because a connection has no good end.

**`Config::from_lookup(get) -> Result<Config, ConfigError>`** reads the configuration
through a function that gives the value of a variable name. It does no I/O of its own, so a
unit test gives it a map. `Config::from_env()` calls it with the environment.

| Variable | Needed | Meaning |
| --- | --- | --- |
| `HERA_PLUGIN_TOKEN` | yes | The plugin token of the core. The core has the variable of the same name. |
| `HERA_CORE_ADDR` | no | The address of the plugin socket of the core. The default is `127.0.0.1:7878`, the default listen address of the core. |

The plugin does not check the form of the token. The core has that rule, and the SDK reports
a refusal. An empty `HERA_PLUGIN_TOKEN` is an error here, because it can never work. A value
that is not Unicode text is an error too, for both variables. An empty `HERA_CORE_ADDR`
counts as absent, as in the core. The crate has a type `Lookup` of its own for the three
answers of the environment: a value, absent, and not text.

The plugin gives `HERA_CORE_ADDR` to the SDK as text and does not parse it. So a host name
with a port works, as in a container. A wrong address shows as a failed connection, with
exit code 1. The
`Debug` text of `Config` hides the token.

The plugin id is `ping`, and the version text of the hello is the version of the crate.

### The binary

`main.rs` is the part that does I/O at the edge:

1. Start the log output with `tracing-subscriber`. `RUST_LOG` sets the level, and the default
   is `info`.
2. Read the configuration. On an error, log it and exit with code 2.
3. Install the handlers for SIGINT and SIGTERM. On an error, log it and exit with code 1.
4. Run the work and wait for a signal at the same time, with one `tokio::select!`, as the
   `main.rs` of the core does. A signal ends the program with code 0. The program then drops
   the client, which closes the connection.

The work is a function of its own:

1. Connect once with `hera_rs::connect`, with a time limit of 15 seconds. On an error, return
   it. At the end of the time limit, return `hera_rs::Error::Io` with the kind `TimedOut`.
   The work function has the error type of the SDK. `main` logs it and exits with code 1. This is
   CUJ 3.
2. Run `serve`.
3. When `serve` returns an error for which `is_fatal()` is false, return it. `main` logs it
   and exits with code 1. That is the case of a core that refuses the registration.
4. If not, log the error and get a new client from `Connector::reconnect`. Go to step 2.

`Connector::reconnect` returns no error. While the core is down, it tries again with its
wait. A signal still ends the program, because the `select!` drops the work.

The exit codes are the ones of the core: 0 for a signal, 1 for a failure, 2 for a wrong
configuration.

No test runs `main.rs`. It holds the loop of the work, the `select!` and the exit codes. The
CI job of T16, which starts the binary against a real core, is the check for them.

### The test of the full loop

The test is in `hera-core`, in a new test module `crates/hera-core/src/ping_tests.rs`, beside
`sdk_tests.rs` and for the same reason: `accept_loop` is visible only in the crate.
`hera-core` gets `hera-plugin-ping` as a dev-dependency. The dependency has one direction in
each build: the plugin never depends on `hera-core`.

The test starts `SocketServer::accept_loop` with streams in memory and `runtime::run` with
`FakeMatrix` and `MemStore`. The room of the test is in `RouterState::rooms`, and the command
prefix is `!`. Then:

1. The test does the hello of the plugin with `Plugin::handshake` on a stream in memory, and
   starts `hera_plugin_ping::serve` on that client in a task.
2. It waits until the core has the command. For that it sleeps 1 millisecond on the paused
   clock of tokio. A test with `start_paused = true` runs on one thread, and
   [that clock](https://docs.rs/tokio/latest/tokio/time/fn.pause.html) moves only when no
   task can run. No task of the test blocks a thread, and no timer of the core is shorter
   than 1 millisecond. So at that moment the plugin has its response to the registration.
3. It puts the Matrix input `!ping` in the input queue of the runtime, as the Matrix transport
   does. Then it waits in the same way until `FakeMatrix` has a send.
4. It checks that `FakeMatrix` got exactly one send: a `Reply` in the room of the message,
   to the event id of the message, with the body `pong`.

More cases in the same module:

* A message `!pong` gives no send. The test then sends `!ping` and checks that `FakeMatrix`
  has exactly one send, so the check does not depend on the wait alone.
* After the connection of the plugin ends, a new connection with a new `serve` answers again.
  The test keeps a copy of the `Writers` of the server. It ends the first connection from
  the side of the core, with `Writers::close` for connection number 1. The first `serve`
  then returns `Closed`. The test sleeps 1 millisecond in the same way before the second
  hello, because the core frees the id `ping` only when its loop handled the end.

  The core removes a connection with its commands when
  the connection ends, so the second connection registers `ping` again. This is the part of
  CUJ 2 that a test in memory can show.

The router has its own tests for a message with no prefix and for a room that is not in the
list.

The unit tests of the crate cover `answer` and `Config` with plain values. They cover `serve`
against a scripted core: a task at the other end of a stream in memory, which sends the bytes
that the test chose. The SDK has such a helper for its own tests, and it is not public. This
crate has a small one of its own. The cases:

* the registration
* a reply
* `busy` (CUJ 4)
* a failure response to the registration, which ends `serve` with an error that is not fatal
* the end of the connection

## Alternatives Considered

### Alternative A: The test in `crates/hera-core/tests/`, over a real TCP socket on loopback

That is the text of the plan.

* **Pros**: It also runs `SocketServer::run` and `hera_rs::connect`.
* **Cons**: A test with a real socket. Such a test can fail for a port that is in use, and it
  needs the real clock. The tests of the socket server use streams in memory for that reason
  ([plugin socket design](plugin-socket.md)).
* **Reason for Rejection**: The rule of the project. T16 adds the run with real sockets, in a
  CI job with a throwaway homeserver.

### Alternative B: The test in `hera-plugin-ping`, with `accept_loop` made public

* **Pros**: The test is beside the plugin.
* **Cons**: `hera-core` would get a public function that exists for tests, and the plugin
  would build `matrix-sdk` for its tests.
* **Reason for Rejection**: The test module in `hera-core` needs no new public API. The
  [design of the SDK](plugin-sdk.md) rejects the same idea for its test.

### Alternative C: A binary only, with no library

* **Pros**: One file.
* **Cons**: No test can run the code of the plugin on a stream in memory.
* **Reason for Rejection**: The full loop must run the real code of the plugin.

### Alternative D: The plugin sends `pong` again after `busy`

* **Pros**: The user always gets an answer.
* **Cons**: The answer can come a minute late, and the plugin needs a clock and a queue.
* **Reason for Rejection**: An example must stay short. A comment at the line names the
  choice, so an author of another plugin decides for their own case.

## Risks & Mitigations

* **Risk:** an author copies the plugin and keeps the choice to drop a reply after `busy`,
  where their plugin needs the reply. **Mitigation:** a comment at that line names the
  choice.
* **Risk:** an operator changes the token of the core while the plugin runs. The plugin then
  tries for ever and logs a warning for each try, and it does not exit. **Mitigation:** the
  warnings name the refusal. The operator starts the plugin again with the new token.
* **Risk:** the plugin starts before the core and exits. **Mitigation:** the README says that
  the plugin needs a supervisor.
* **Risk:** `main.rs` has no test and breaks in silence. **Mitigation:** it is short, and the
  CI job of T16 starts the binary against a real core.

## Future Improvements

* A container image, with T16.

## Detailed Implementation Plan

The plan is in
[`docs/superpowers/plans/2027-01-02-ping-plugin.md`](../superpowers/plans/2027-01-02-ping-plugin.md).
