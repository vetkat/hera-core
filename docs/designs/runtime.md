# The runtime: configuration, the effect loop and `main`

* **Author:** Vetkat, drafted by Claude
* **Status:** In Review
* **Date:** 2027-01-02

--------------------------------------------------------------------------------

## Overview

The core has four parts that work and that nothing connects: the router (`decide`), the plugin
socket, the Matrix transport and the property store. This design is task T12 of the
[implementation plan](../superpowers/plans/2026-06-26-hera-core.md). It adds the three parts
that make one program of them:

* `config.rs` reads the configuration from environment variables.
* `runtime.rs` is the loop that takes each `Input`, calls `decide`, and performs each `Action`
  that the router returns.
* `main.rs` is the binary `hera`. It builds the real parts and starts the loop.

The plan for T12 is out of date in several places. The notes under its heading list them. This
design replaces the text of the plan for T12.

### Terms

* **Input**: something that happened, such as a request of a plugin or a Matrix message.
* **Action**: what the router wants done, such as "send these bytes to connection 3". The
  router does no I/O. The runtime performs the actions.
* **Effect traits**: `PluginSocket`, `MatrixTransport` and `PropertyStore`. The runtime talks
  to the outside only through them, so a test gives it fakes.
* **Response**: the answer of the core to one request of a plugin. It names the request in its
  field `did`.

## The Problem

1. The loop must not wait for the homeserver. `MatrixTransport::send` and `members` can take
   30 seconds each. A loop that waits for them gives no plugin an answer in that time.
2. The messages of one plugin must reach a room in the order in which the plugin sent them.
3. The router cannot log. The operator must still see a `hello` that ends in a close, and
   a configuration that makes the bot silent.
4. The secrets of the configuration must not reach a log.
5. Each rule must have a test that uses no network, no disk and no clock.

## Goals

1. `Config::from_env()` gives a checked configuration or an error that names the variable.
2. `runtime::run` owns the `RouterState` and performs each action.
3. A stall of the homeserver does not stop the answers to plugins.
4. The binary `hera` starts from the environment and ends with an error code when it cannot
   run.
5. The runtime has tests with `MemStore`, `FakeMatrix` and a fake socket. One more test sends
   500 messages through the real socket server on an in-memory stream.

## Non-Goals

* A configuration file. Environment variables fit a container and a SOPS secret.
* A change of configuration while the bot runs.
* A clean shutdown that waits for the Matrix queue. On a signal the process ends.
* The deploy manifests. T16.
* A test of `main`. It only builds the real parts.

## Open Questions

For the maintainer. None blocks the build: each has a default that the build uses.

1. **The default listen address** is `127.0.0.1:7878`. Is another port wanted?
2. **The response to `members` can come late.** See "The order of responses". It is a rule of
   the protocol that a plugin author sees. It goes into `CHANGELOG.md`.

## Critical User Journeys (CUJs)

### CUJ 1: A plugin counts messages

* **Given** a running bot with the room `!r:hs` in `HERA_ROOMS`.
* **When** a plugin connects, sends `hello`, subscribes to `MESSAGE`, and a user writes in the
  room.
* **Then** the plugin gets the event. It sends `property set count 1` and gets `ok`. A later
  `property get count` gives `1`.
* **Covered by:** `a_plugin_gets_a_message_and_uses_the_store`.

### CUJ 2: The homeserver does not answer

* **Given** a `send` that waits for the homeserver.
* **When** another plugin sends `property get`.
* **Then** that plugin gets its response at once.
* **Covered by:** `a_send_that_waits_does_not_stop_the_loop`.

### CUJ 3: An operator forgets the rooms

* **Given** no `HERA_ROOMS`.
* **When** the bot starts.
* **Then** it runs, and logs a warning that it works in no room.
* **Covered by:** `an_empty_list_of_rooms_gives_a_warning`.

## Technical Plan (Architecture)

### Configuration

`Config::from_lookup(get)` is a pure function. `get` gives the value of a variable name, or
nothing. `Config::from_env()` calls it with `std::env::var`. The tests give a map.

| Variable | Needed | Meaning |
| --- | --- | --- |
| `HERA_HOMESERVER_URL` | yes | The URL of the homeserver. |
| `HERA_USER_ID` | yes | The Matrix id of the bot. It must start with `@`. |
| `HERA_DEVICE_ID` | yes | The device id of the manual login. |
| `HERA_ACCESS_TOKEN` | yes | The access token of the manual login. |
| `HERA_STORE_DIR` | yes | The directory of the store of `matrix-sdk`. |
| `HERA_STORE_PASSPHRASE` | yes | The passphrase of that store. |
| `HERA_RECOVERY_KEY` | no | The recovery key of the account. |
| `HERA_PLUGIN_TOKEN` | yes | The token that a plugin gives in `hello`. At most 1024 bytes. |
| `HERA_PROPERTY_DB` | yes | The path of the SQLite file of the property store. |
| `HERA_LISTEN_ADDR` | no | The address for plugins. Default `127.0.0.1:7878`. |
| `HERA_ADMINS` | no | Matrix ids, with commas between them. Each must start with `@`. |
| `HERA_ROOMS` | no | Room ids, with commas between them. Each must start with `!`. |
| `HERA_COMMAND_PREFIX` | no | Default `!`. |

The rules:

* A needed variable that is absent or empty is an error. The error names the variable and
  never a value.
* Spaces around an entry of a list are removed. An empty entry is dropped.
* A token of more than 1024 bytes is an error. The first frame of a connection has at most
  4096 bytes, and a `hello` must fit in it with the plugin id.
* The `Debug` text of `Config` shows no access token, passphrase, recovery key or plugin token.
* `Config::warnings()` is pure. It gives one text for an empty list of rooms and one for an
  empty command prefix. `main` logs them at `warn`.

### The loop

```text
socket server ─┐                      ┌─> PluginSocket (send, close)
               ├─> Input ─> decide ─> ├─> PropertyStore, then PluginSocket
Matrix sync  ──┘            (state)   └─> Matrix queue ─> worker ─> MatrixTransport
```

`runtime::run(state, inbound, effects)` takes inputs until the channel closes. For each input
it calls `decide` and performs the actions in their order:

| Action | What the loop does |
| --- | --- |
| `ToPlugin(conn, frame)` | `socket.send(conn, frame)`. It returns at once. |
| `CloseConnection(conn)` | `socket.close(conn)`. |
| `Property { conn, did, op }` | It waits for the store, builds the response, and sends it. |
| `Matrix(action)` | It puts the action in the Matrix queue. |
| `MembersQuery { conn, did, room }` | It puts the query in the Matrix queue. |

After each input the loop gives other tasks a turn (`tokio::task::yield_now`), so that the
tasks of the socket can write.

### The Matrix queue

One task, the worker, takes the entries of the queue one at a time and calls
`MatrixTransport`. So the sends keep their order, and the loop does not wait.

* The queue holds at most 256 entries.
* When the queue is full, the loop drops a `Matrix` action and logs a warning. For
  a `MembersQuery` it sends the failure response `busy`.
* An error of `send` is logged. The plugin has its `ok` already: the router gives it when the
  request is valid, and the result of the send is not known to the plugin. This is as before.
* The worker sends the response to `members`, or the failure response `members failed`.

**Why one worker.** Two sends at the same time can reach a room in the wrong order. The cost
of one worker: a send that waits 30 seconds holds each send after it.

### The property store in the loop

The loop waits for the store. The store is a local SQLite file, and a call takes a short time.
The gain: the response to a `property` request comes in the order of the requests, with no
queue. The cost: a slow disk slows the loop.

The responses:

| Operation | Response |
| --- | --- |
| `get` | `ok` with `value`: the text, or `null` when the key does not exist. |
| `set`, `delete` | `ok`. |
| `keys` | `ok` with `keys`: the list of keys, with `<plugin_id>.` removed from the front. |
| an error of the store | the failure response `store error`, and a log line. |
| a response larger than a frame | the failure response `response too large`. |

The loop owns the state, so it reads the plugin id of the connection there. The function that
builds the response is pure: it takes the operation, the result of the store and the plugin
id.

### The order of responses

A plugin gets the responses to its requests in the order of the requests, with one exception:
the response to `members` comes when the homeserver has answered. Responses to later requests
can come before it. Two `members` responses keep their order. A plugin that waits for
a `members` response reads until a response with `did` equal to `members` comes.

### What the loop logs

* A `hello` that ends in a close: at `warn`, with the connection number and the plugin id of
  the request. Never the token.
* A dropped Matrix action, an error of the transport, an error of the store: at `warn`.

### `main`

1. Start `tracing-subscriber`.
2. `Config::from_env()`. On an error, print it and end with code 2.
3. Log each text of `Config::warnings()`.
4. Open the property store. Connect the Matrix client. Bind the listener.
5. Make the input channel (1024 entries) and the `RouterState` from the configuration.
6. Run four things and end when one of them ends: the loop, the sync (`run_sync`), the socket
   server, and the wait for Ctrl-C. An end that is not Ctrl-C is an error, with code 1.

## Alternatives Considered

### Alternative A: The loop waits for each action

* **Pros:** the simplest loop. Each response is in order.
* **Cons:** a stall of the homeserver stops the bot for each plugin.
* **Reason for Rejection:** Problem 1.

### Alternative B: One queue and one worker for each connection

Each action for a plugin goes through the worker of its connection.

* **Pros:** the response to `members` is in order too.
* **Cons:** up to 64 workers and queues, and a rule for a full queue in each. A `members` call
  that waits holds each event for that plugin.
* **Reason for Rejection:** more parts for one gain, the order of `members`. The field `did`
  gives a plugin that order at no cost.

### Alternative C: The property store in the queue too

* **Cons:** the response to a `property` request then comes after later direct responses.
* **Reason for Rejection:** the store is local and fast.

## Risks & Mitigations

* **A slow disk slows the loop.** *Mitigation:* none now. Future: a blocking task for the
  store.
* **A full Matrix queue drops a message of a plugin that got `ok`.** *Mitigation:* the warning
  in the log. It needs 256 waiting sends, which is a homeserver that is down.
* **`main` has no test.** *Mitigation:* it has no branch but the error paths. T14 runs the
  whole loop with a plugin.
* **The sync ends with an error and the bot ends.** *Mitigation:* the deployment starts it
  again. T16.

## Future Improvements

* A clean shutdown that empties the Matrix queue.
* A protocol ping for plugins that hang.

--------------------------------------------------------------------------------

## Detailed Implementation Plan

The plan is in [`2027-01-02-runtime.md`](../superpowers/plans/2027-01-02-runtime.md).
