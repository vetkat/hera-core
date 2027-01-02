# Property store (T9)

* **Author:** Vetkat, drafted by Claude
* **Status:** In Review
* **Date:** 2026-12-29

--------------------------------------------------------------------------------

## Overview

Hera is a chat bot for Matrix. It has a core, which is one process, and plugins, which are
separate processes in any language. A plugin connects to the core over a socket. The two exchange
messages in frames of at most 1 MiB. The part of the core that decides what to do with a message
is the router.

The router is pure: it does no input or output, and returns each effect as a value, an
`Action`. A second part, the runtime, will run the actions. The runtime runs them through three
effect traits: `MatrixTransport` for Matrix, `PluginSocket` for the plugin sockets,
and `PropertyStore`, the subject of this design.

Plugins keep small pieces of state, for example a counter or a setting, in a key-value store that
the core owns. The router already turns each `property` request of a plugin into an
`Action::Property` value that names an operation and a key. Nothing performs that operation yet.
This design adds the store itself: one trait, `PropertyStore`, with a SQLite implementation for
production and an in-memory implementation for tests.

This is task T9 of the [implementation plan](../superpowers/plans/2026-06-26-hera-core.md)
(heading "Task 9") and [issue #2](https://github.com/vetkat/hera-core/issues/2). The runtime that
connects the store to the router is task T12 and is not part of this design.

## The Problem

A plugin that restarts loses its state unless the core stores it. The core must store it in a way
that keeps one rule true: a plugin reaches only its own keys.

The router keeps half of that rule. It puts the id of the plugin and a dot in front of each key and
each prefix. So when plugin `ping` asks for the key `count`, the router makes it `ping.count`, and
when the plugin lists its keys, the router makes the prefix `ping.`. A plugin gives its id in its
first request, `hello`. The router refuses an id that is empty or contains a dot, and accepts any
other id. See `decide_property` and `decide_hello` in
[router.rs](../../crates/hera-core/src/router.rs).

The store must keep the other half. The router can ask for all keys with the prefix `ping.`.
Then the store must return the keys that start with exactly those bytes, and no other key. The
code in the plan does not do this. It lists keys with the SQL pattern match
`key LIKE prefix || '%'`.

In SQLite, `LIKE` reads `_` and `%` in the prefix as wildcards, and it ignores the case of ASCII
letters. A plugin id may contain `_`, `%` and capital letters. So with the code of the plan:

* Plugin `a_b` lists the prefix `a_b.` and also gets the key names of plugin `axb`.
* Plugin `ping` lists the prefix `ping.` and also gets the key names of plugin `PING`.

The leak is of key names only, because `get` uses an exact comparison. It is still a wrong answer
to the plugin. The in-memory store of the plan does not have the fault, so a test with the
in-memory store would not show it.

The plan also leaves the order of the listed keys open. The in-memory store returns them sorted and
SQLite returns them in no fixed order, so the two stores can answer differently.

## Goals

* One trait, `PropertyStore`, with the operations `get`, `set`, `delete` and `keys`. The runtime
  holds it as `Arc<dyn PropertyStore>` (plan, heading "Task 12").
* `SqliteStore`: the store for production. It keeps the data in one SQLite file.
* `MemStore`: the store for tests. It keeps the data in memory.
* When no operation fails, both stores give the same answers. One shared set of tests and one
  comparison on random operations check this.
* `keys(prefix)` returns exactly the keys that start with the bytes of `prefix`, in ascending byte
  order. No character has a special meaning.
* The code of the stores calls no operation that panics on bad input. Each failure that it detects
  is a return value.

## Non-Goals

* The link from the store to the router. T12 does that: it runs each `Action::Property` and sends
  the response to the plugin.
* The other two effect traits, `PluginSocket` (T10) and `MatrixTransport` (T11).
* Limits on the number of keys, or on the size of a key or a value. A frame is at most 1 MiB, and
  that bounds one key and one value.
* Encryption of the stored values.
* Transactions that span more than one operation.
* A change to the namespace rule in the router.
* Protection against a hostile plugin. See "Trust" under Risks & Mitigations.

## Open Questions

None.

## Critical User Journeys (CUJs)

T12 is not written, so each journey describes what the runtime will ask of the store.

### CUJ 1: A plugin keeps a value across a restart of the bot

* **Given**: The bot runs with a `SqliteStore` on a file. Plugin `ping` stored the value `3`
  under its key `count`, so the store holds `ping.count`.
* **When**: The bot stops and starts again, and the runtime calls `get("ping.count")`.
* **Then**: The result is `Some("3")`.
* **Covered by**: The reopen test, in part. It shows that a second store on the same database
  still has the data. No automated test stops a process or uses a real file. See
  "Persistence is not tested on a real file" under Risks & Mitigations.

### CUJ 2: A plugin lists its keys

* **Given**: The store holds `ping.count`, `ping.name`, `pong.count` and `PING.secret`.
* **When**: Plugin `ping` sends `property keys`. The runtime calls `keys("ping.")`.
* **Then**: The result is `["ping.count", "ping.name"]`, in that order.
* **Covered by**: Shared test cases 4 and 6.

### CUJ 3: A plugin id with a wildcard character

* **Given**: The store holds `a_b.x` and `axb.y`.
* **When**: Plugin `a_b` lists its keys. The runtime calls `keys("a_b.")`.
* **Then**: The result is `["a_b.x"]`.
* **Covered by**: Shared test case 5.

### CUJ 4: A test of the runtime

* **Given**: A test builds the runtime with `MemStore::default()`.
* **When**: The test sends a `property set` request and then a `property get` request.
* **Then**: The test gets the value back, and the store opened no file.
* **Covered by**: The shared test cases, which run against `MemStore`. The runtime test itself is
  part of T12.

## Technical Plan (Architecture)

```text
plugin request ──> router `decide` ──> Action::Property { op }      (exists, pure)
                                              │
                                              ▼
                                   runtime (T12, not in this design)
                                     │ calls              ▲ result: value, or full keys
                                     ▼                    │
                                  trait PropertyStore ────┘
                                   │                │
                              SqliteStore        MemStore
                             (one SQLite file)  (a map in memory)

runtime (T12) ──> removes `<plugin_id>.` from each key ──> response to the plugin
```

### The trait

`PropertyStore` lives in a new module `traits`. It has four asynchronous methods:

| Method | Returns | Meaning |
| --- | --- | --- |
| `get(key)` | the value, or nothing | Reads one key. |
| `set(key, value)` | nothing | Writes one key. It replaces an old value. |
| `delete(key)` | nothing | Removes one key. It succeeds when the key does not exist. |
| `keys(prefix)` | a list of keys | Lists the keys that start with `prefix`. |

Each method can fail and then returns an error. Keys and values are text. The trait requires
`Send + Sync`, so that the runtime can hold one store in an `Arc` and use it from any task of
tokio.

The pinned Rust version, 1.101, refuses `dyn PropertyStore` when the trait has a plain `async fn`
(error E0038, checked with that compiler). The crate `async-trait` makes it possible, and the plan
names it. It becomes a new dependency of `hera-core`. `MatrixTransport` (T11) is asynchronous and
needs the same crate, so all three effect traits get one style.

The store does not know about plugins. It treats a key as bytes. The namespacing stays in the
router, in one place. So `keys` returns full keys, for example `ping.count`. The runtime of T12
removes the plugin id and the dot before it answers the plugin. It can find that boundary because
a plugin id has no dot.

### The contract of `keys`

`keys(prefix)` returns each stored key `k` for which `k` starts with `prefix`, compared byte for
byte, and no other key. The result is in ascending byte order and has no duplicates. An
empty prefix returns all keys.

### MemStore

A `BTreeMap<String, String>` behind a `std::sync::Mutex`. `keys` filters all keys of the map with
`starts_with`. A `BTreeMap` of `String` keeps byte order, so the result is already in order.
`MemStore` implements the contract directly. It is the reference in the comparison test.

### SqliteStore

One `rusqlite::Connection` behind a `std::sync::Mutex`. `rusqlite` is built with its `bundled`
feature, so the build needs no SQLite on the machine.

One table:

```sql
CREATE TABLE IF NOT EXISTS properties (key TEXT PRIMARY KEY NOT NULL, value TEXT NOT NULL)
```

* `get`: selects the value where the key is equal.
* `set`: inserts the row, or updates the value when the key exists (`ON CONFLICT(key) DO UPDATE`).
* `delete`: deletes the row where the key is equal.
* `keys`: selects the keys that are not smaller than the prefix, sorted by key. Rust code then
  takes rows while the key starts with the prefix, and stops at the first key that does not.

`keys` works because SQLite compares text bytes with `memcmp` under its default collation. Rust
uses the same order for `String`. In that order all keys with one prefix are next to each
other. The first of them is the first key that is not smaller than the prefix.

The comparison with the prefix happens in Rust with `str::starts_with`. So SQL wildcards,
letter case and zero bytes have no special meaning. A zero byte can be in a key because a JSON
string can hold one, and some SQL functions stop at it. `EXPLAIN QUERY PLAN` for the query
reports a search on the index of the primary key (checked with the bundled SQLite 3.46). So
the query does not read the rows before the prefix.

Two constructors: `open(path)` opens or creates the file, and `open_in_memory()` makes a database
in memory. Both run the same setup, which creates the table when it does not exist. SQLite reads a
path that starts with `file:` as a URI. The reopen test uses that. A deployment gives a plain
path.

The setup changes no setting of SQLite, because nobody measured a write time that gives a
reason. On a file, the bundled SQLite then uses a rollback journal and `synchronous = FULL`.
SQLite documents two things for this setting. A commit survives a crash of the process. After
a power loss SQLite can roll the last commit back, without damage to the file.

### Locks

Both stores take the lock, do the work and release the lock inside one method call. No method
waits on another task while it holds the lock. A thread that panics while it holds the lock
poisons the lock. Then the store takes the data out of the lock and continues.

Each method
does one map operation or one SQL statement under the lock. So no rule of the store spans two
steps that a panic could separate. This is a choice of the implementation, and no part of the
contract.

## Alternatives Considered

### Alternative A: `LIKE prefix || '%'`, as in the plan

* **Pros**: One line of SQL.
* **Cons**: `_` and `%` in the prefix are wildcards, and `LIKE` ignores ASCII case. Two plugins can see
  the key names of each other. `ESCAPE` and `PRAGMA case_sensitive_like` can fix it, but then the
  rule depends on two details that a later change can drop.
* **Reason for Rejection**: It gives wrong answers for some plugin ids, and the in-memory store
  would hide the fault in tests.

### Alternative B: `substr(key, 1, length(?1)) = ?1`

* **Pros**: No wildcards. The filter stays in SQL.
* **Cons**: It reads every row of the table. `length` of a text value stops at a zero byte, so a
  key with a zero byte would compare differently from the in-memory store.
* **Reason for Rejection**: The range query reads only from the first matching row on, and it
  compares in Rust, where the in-memory store compares too.

### Alternative C: Forbid `_`, `%` and capital letters in plugin ids

* **Pros**: The plan code becomes safe without a change to the store.
* **Cons**: It changes the protocol for plugin authors. The store would stay correct only as long
  as the router keeps that rule.
* **Reason for Rejection**: The store can be correct for all keys with a few more lines of code,
  and the protocol stays as it is.

### Alternative D: A synchronous trait, or a runtime that is generic over the store

* **Pros**: Both stores are synchronous inside. A synchronous trait needs no `async-trait`. A
  runtime with a type parameter `S: PropertyStore` can use a plain `async fn` in the trait.
* **Cons**: `MatrixTransport` (T11) must be asynchronous, so a synchronous store gives two styles
  of effect trait. A generic runtime gets one type parameter per effect trait, and the plan passes
  `Arc<dyn …>` values to `runtime::run`.
* **Reason for Rejection**: One style for the three effect traits, as the plan has it. The cost is
  the dependency `async-trait`, which T11 needs too.

### Alternative E: A typed error in place of `anyhow::Error`

* **Pros**: A caller can match on the kind of failure.
* **Cons**: The runtime does the same for each failure: it sends a failure response to the plugin
  and writes a log line. No caller needs the kind.
* **Reason for Rejection**: No use for it yet. The plan uses `anyhow`.

## Risks & Mitigations

* **Trust.** Each plugin logs in with the one shared token and states its own id. A plugin that
  states the id `ping` gets the keys and values of `ping`. So the namespace keeps plugins from
  touching the keys of each other by accident. It does not stop a hostile plugin.

  The bot runs plugins that its operator chose and trusts. This design judges the risks below on that basis.

  *Mitigation*: none in this task. Issue #24 records that two connections can use one plugin id.
* **A write blocks the caller.** A call to SQLite blocks the thread until it returns, and a write
  waits for the disk. Nobody measured a write time. In T12 the caller is the main loop of the
  bot, so during a write the bot handles no other request or event.

  *Mitigation*: accepted for a bot with
  one instance and trusted plugins, as the plan accepts it under Task 9. A measurement on the
  target storage can show a problem. Then the choices are other SQLite settings (write-ahead
  log, `synchronous`) or a loop in T12 that does not wait for the store.
* **Size.** Nothing limits the number of keys of a plugin. `keys` returns all matches in one list,
  so a plugin with very many keys can get a response that is larger than the frame limit of 1 MiB.
  A plugin can also fill the volume. The plan puts the database of the Matrix client on the same
  volume, so a full volume stops that too.

  *Mitigation*: T12 builds the response and must refuse
  or cut a response that is too large. This task adds no quota, on the basis of trusted plugins.
  The maintainer can ask for one before T12.
* **The file.** Anyone who can read the file can read every value. A second process that locks
  the file, for example a backup tool, makes a call of the bot fail with an error, because no busy
  timeout is set.

  *Mitigation*: the deployment gives the volume to the bot only, and the plan runs
  one instance (`replicas: 1`, strategy `Recreate`). A failed call is a failure response to the
  plugin, not a crash.
* **Persistence is not tested on a real file.** The project rule says that tests never use the
  real disk. The reopen test uses a named database in memory. It shows that the setup keeps the
  data of a database that exists. It does not show that a file survives a stop of the process, and
  it does not cover the errors of `open` on a bad path.

  *Mitigation*: that a file survives is a
  property of SQLite. The manual test at the end of the plan (T16) should get one more step: set a
  value, restart the bot, read the value. This task writes that in the plan under Task 16.
* **Version of SQLite shared with the Matrix client.** Cargo allows one crate that links SQLite in
  a build. `matrix-sdk-sqlite` 0.21, the store of the Matrix client that T11 can add, requires
  `rusqlite` 0.43 (crates.io, 2026-12-29). The workspace pins `rusqlite` 0.32.

  *Mitigation*: T11
  chooses the version of `matrix-sdk` and moves `rusqlite` with it. The store uses only `open`,
  `execute`, `prepare` and `query`. The author tried its queries and the reopen test with both
  `rusqlite` 0.32 and 0.43. This task writes the constraint in the plan under Task 11.
* **Rollout and rollback.** The store creates the table when it does not exist. Nothing uses
  the store until T12, so this change has no effect on a running bot. There is no data to
  migrate. The store would accept an old table with another shape without a check. No such
  table exists.

## Additional Resources

* [Implementation plan](../superpowers/plans/2026-06-26-hera-core.md), headings "Task 9", "Task
  12" and "Task 16".
* [SUPER-SPIRALS](../SUPER-SPIRALS.md): effects behind traits, with fakes in tests.
* [CLAUDE.md](../../CLAUDE.md): the standing rules for each change.

## Future Improvements

* **Quota or paging**: A limit on the keys of one plugin, or a `keys` that returns a part.
* **Schema version**: Set `PRAGMA user_version` when the table needs a second version.

--------------------------------------------------------------------------------

## Detailed Implementation Plan

The plan is in [`2026-12-29-property-store.md`](../superpowers/plans/2026-12-29-property-store.md).

--------------------------------------------------------------------------------

Drafted with EGM.
