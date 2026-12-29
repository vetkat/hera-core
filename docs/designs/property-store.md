# Property store (T9)

* **Author:** Vetkat, drafted by Claude
* **Status:** In Review
* **Date:** 2026-12-29

--------------------------------------------------------------------------------

## Overview

Hera is a chat bot for Matrix. It has a core, which is one process, and plugins, which are
separate processes in any language. A plugin connects to the core over a socket. The two exchange
messages in frames of at most 1 MiB. The part of the core that decides what to do with a message
is the router. The router is pure: it does no input or output, and returns each effect as a value,
an `Action`. A second part, the runtime, will perform the actions. The runtime performs them
through three effect traits: `MatrixTransport` for Matrix, `PluginSocket` for the plugin sockets,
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

The store must keep the other half. When the router asks for all keys with the prefix `ping.`, the
store must return the keys that start with exactly those bytes, and no other key. The code in the
plan does not do this. It lists keys with the SQL pattern match `key LIKE prefix || '%'`. In
SQLite, `LIKE` reads `_` and `%` in the prefix as wildcards, and it ignores the case of ASCII
letters. A plugin id may contain `_`, `%` and capital letters. So with the code of the plan:

* Plugin `a_b` lists the prefix `a_b.` and also gets the key names of plugin `axb`.
* Plugin `ping` lists the prefix `ping.` and also gets the key names of plugin `PING`.

The leak is of key names only, because `get` uses an exact comparison. It is still a wrong answer
to the plugin, and the in-memory store of the plan does not have the fault, so a test with the
in-memory store would not show it.

The plan also leaves the order of the listed keys open. The in-memory store returns them sorted and
SQLite returns them in no fixed order, so the two stores can answer differently.

## Goals

* One trait, `PropertyStore`, with the operations `get`, `set`, `delete` and `keys`. The runtime
  holds it as `Arc<dyn PropertyStore>` (plan, heading "Task 12").
* `SqliteStore`: the store for production. It keeps the data in one SQLite file.
* `MemStore`: the store for tests. It keeps the data in memory.
* When no operation fails, both stores give the same answers. One shared set of tests and one
  randomized comparison check this.
* `keys(prefix)` returns exactly the keys that start with the bytes of `prefix`, in ascending byte
  order. No character has a special meaning.
* The code of the stores calls no operation that panics on bad input. Each failure that it detects
  is a return value.

## Non-Goals

* Connecting the store to the router. T12 does that: it performs each `Action::Property` and sends
  the response to the plugin.
* The other two effect traits, `PluginSocket` (T10) and `MatrixTransport` (T11).
* Limits on the number of keys, or on the size of a key or a value. A frame is at most 1 MiB, and
  that bounds one key and one value.
* Encryption of the stored values.
* Transactions that span more than one operation.
* A change to the namespacing in the router.
* Protection against a hostile plugin. See "Trust" under Risks & Mitigations.

## Open Questions

None.

## Critical User Journeys (CUJs)

T12 is not written, so each journey describes what the runtime will ask of the store.

### CUJ 1: A plugin keeps a value across a restart of the bot

* **Given**: The bot runs with a `SqliteStore` on a file. Plugin `ping` has stored the value `3`
  under its key `count`, so the store holds `ping.count`.
* **When**: The bot stops and starts again, and the runtime calls `get("ping.count")`.
* **Then**: The result is `Some("3")`.
* **Covered by**: The reopen test, in part. It shows that a store that is opened a second time on
  the same database still has the data. No automated test stops a process or uses a real file. See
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
* **Then**: The test gets the value back, and no file was opened.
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
byte, and no other key. The result is sorted in ascending byte order and has no duplicates. An
empty prefix returns all keys.

### MemStore

A `BTreeMap<String, String>` behind a `std::sync::Mutex`. `keys` filters all keys of the map with
`starts_with`. A `BTreeMap` of `String` is sorted in byte order, so the result is already sorted.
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

`keys` works because SQLite compares text bytes with `memcmp` under its default collation, which
is the same order as Rust uses for `String`. In that order all keys with one prefix are next to
each other, and the first of them is the first key that is not smaller than the prefix. The
comparison with the prefix happens in Rust with `str::starts_with`, so SQL wildcards, letter case
and zero bytes have no special meaning. A zero byte can be in a key because a JSON string can hold
one, and some SQL functions stop at it. `EXPLAIN QUERY PLAN` for the query reports a search on the
index of the primary key (checked with the bundled SQLite 3.46), so the query does not read the
rows before the prefix.

Two constructors: `open(path)` opens or creates the file, and `open_in_memory()` makes a database
in memory. Both run the same setup, which creates the table when it does not exist. SQLite reads a
path that starts with `file:` as a URI. The reopen test uses that. A deployment gives a plain
path.

The setup changes no setting of SQLite, because no write time was measured that gives a reason.
On a file, the bundled SQLite then uses a rollback journal and `synchronous = FULL`. SQLite
documents for this setting that a commit survives a crash of the process, and that after a power
loss the last commit can be rolled back, without damage to the file.

### Locks

Both stores take the lock, do the work and release the lock inside one method call. No method
waits on another task while it holds the lock. If the lock is poisoned, because a thread panicked
while it held the lock, the store takes the data out of the lock and continues. Each method does
one map operation or one SQL statement under the lock, so no rule of the store spans two steps
that a panic could separate. This is a choice of the implementation, not a part of the contract.

## Alternatives Considered

### Alternative A: `LIKE prefix || '%'`, as in the plan

* **Pros**: One line of SQL.
* **Cons**: `_` and `%` in the prefix are wildcards, and ASCII case is ignored. Two plugins can see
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
  touching the keys of each other by accident. It does not stop a hostile plugin. The bot runs
  plugins that its operator chose and trusts. The risks below are judged on that basis.
  *Mitigation*: none in this task. Issue #24 records that two connections can use one plugin id.
* **A write blocks the caller.** A call to SQLite blocks the thread until it returns, and a write
  waits for the disk. No write time was measured. In T12 the caller is the main loop of the bot,
  so during a write no other request or event is handled. *Mitigation*: accepted for a bot with
  one instance and trusted plugins, as the plan accepts it under Task 9. If a measurement on the
  target storage shows a problem, the choices are other SQLite settings (write-ahead log,
  `synchronous`) or a loop in T12 that does not wait for the store.
* **Size.** Nothing limits the number of keys of a plugin. `keys` returns all matches in one list,
  so a plugin with very many keys can get a response that is larger than the frame limit of 1 MiB.
  A plugin can also fill the volume. The plan puts the database of the Matrix client on the same
  volume, so a full volume stops that too. *Mitigation*: T12 builds the response and must refuse
  or cut a response that is too large. This task adds no quota, on the basis of trusted plugins.
  The maintainer can ask for one before T12.
* **The file.** Anyone who can read the file can read every value. A second process that locks
  the file, for example a backup tool, makes a call of the bot fail with an error, because no busy
  timeout is set. *Mitigation*: the deployment gives the volume to the bot only, and the plan runs
  one instance (`replicas: 1`, strategy `Recreate`). A failed call is a failure response to the
  plugin, not a crash.
* **Persistence is not tested on a real file.** The project rule says that tests never use the
  real disk. The reopen test uses a named database in memory. It shows that the setup keeps the
  data of a database that exists. It does not show that a file survives a stop of the process, and
  it does not cover the errors of `open` on a bad path. *Mitigation*: that a file survives is a
  property of SQLite. The manual test at the end of the plan (T16) should get one more step: set a
  value, restart the bot, read the value. This task writes that in the plan under Task 16.
* **Version of SQLite shared with the Matrix client.** Cargo allows one crate that links SQLite in
  a build. `matrix-sdk-sqlite` 0.21, the store of the Matrix client that T11 can add, requires
  `rusqlite` 0.43 (crates.io, 2026-12-29). The workspace pins `rusqlite` 0.32. *Mitigation*: T11
  chooses the version of `matrix-sdk` and moves `rusqlite` with it. The store uses only `open`,
  `execute`, `prepare` and `query`, and its queries and the reopen test were tried with both
  `rusqlite` 0.32 and 0.43. This task writes the constraint in the plan under Task 11.
* **Rollout and rollback.** The table is created when it does not exist. Nothing uses the store
  until T12, so this change has no effect on a running bot. There is no data to migrate. An old
  table with another shape would be accepted without a check; no such table exists.

## Additional Resources

* [Implementation plan](../superpowers/plans/2026-06-26-hera-core.md), headings "Task 9", "Task
  12" and "Task 16".
* [SUPER-SPIRALS](../SUPER-SPIRALS.md): effects behind traits, with fakes in tests.
* [CLAUDE.md](../../CLAUDE.md): the standing rules for each change.

## Future Improvements

* **Quota or paging**: A limit on the keys of one plugin, or a `keys` that returns a part.
* **Schema version**: Set `PRAGMA user_version` when a second version of the table is needed.

--------------------------------------------------------------------------------

## Detailed Implementation Plan

The lint rules of the workspace deny `unwrap`, `expect`, `panic!`, `todo!` and `unimplemented!`
in all code, tests included. The test module of `store.rs` carries `#[allow(clippy::unwrap_used)]`,
as the test modules of the crate `hera-proto` do, so tests can use `unwrap` and nothing else from
that list. `lib.rs` has `#![deny(missing_docs)]`: each public item, also each `pub mod` line, gets
a `///` doc comment, in the style of the existing lines in `lib.rs`.

Work in these phases. Each ends with a build that passes and a commit.

1. Files 1 to 4 and file 6 with `pub mod traits;` only. Check: `cargo build --all`.
2. In file 5: `MemStore` as a struct with no trait implementation, and the shared test cases for
   `MemStore`. Add `pub mod store;` to file 6. The tests do not compile, because `MemStore` does
   not implement the trait. That is the expected failure. Then implement the trait for `MemStore`.
   The tests pass.
3. In file 5: `SqliteStore` with its two constructors and no trait implementation, the shared
   cases for `SqliteStore`, the reopen test and the randomized comparison. Expected failure as in
   phase 2. Then implement the trait. The tests pass.
4. The check of the tests from the Verification Plan.
5. Files 7 to 13. Check: the lint commands of the Verification Plan.

The title of the pull request is `feat(core): property store with SQLite and in-memory
implementations`.

### Target Files to Create/Modify

#### 1. `Cargo.toml` (Modify)

* **Type / Scope**: Workspace manifest.
* **Proposed Changes**: Add `async-trait = "0.1"` to `[workspace.dependencies]`. The trait needs it
  to be usable as `dyn PropertyStore`.

#### 2. `crates/hera-core/Cargo.toml` (Modify)

* **Type / Scope**: Crate manifest.
* **Proposed Changes**: Add `async-trait.workspace = true` to `[dependencies]`. `tokio`, `rusqlite`
  and `anyhow` are already there.

#### 3. `Cargo.lock` (Modify)

* **Type / Scope**: Lock file.
* **Proposed Changes**: Cargo changes it when the crate is built. Do not edit by hand.

#### 4. `crates/hera-core/src/traits.rs` (Create)

* **Type / Scope**: Rust module with the effect traits. T10 and T11 add the other two traits here.
* **Proposed Changes**: A module doc comment, and the public trait:

  ```rust
  #[async_trait::async_trait]
  pub trait PropertyStore: Send + Sync {
      async fn get(&self, key: &str) -> anyhow::Result<Option<String>>;
      async fn set(&self, key: &str, value: &str) -> anyhow::Result<()>;
      async fn delete(&self, key: &str) -> anyhow::Result<()>;
      async fn keys(&self, prefix: &str) -> anyhow::Result<Vec<String>>;
  }
  ```

  Each method has a doc comment, because `lib.rs` has `#![deny(missing_docs)]`. The doc comment
  of `keys` states the contract of the section "The contract of `keys`", and that the keys are
  full keys. The doc comment of `delete` states that a missing key is not an error.

#### 5. `crates/hera-core/src/store.rs` (Create)

* **Type / Scope**: Rust module with both stores and their tests.
* **Proposed Changes**:
  * `pub struct MemStore` with a private field `Mutex<BTreeMap<String, String>>`. It derives
    `Default` and `Debug`. It implements `PropertyStore` as the section "MemStore" describes.
  * `pub struct SqliteStore` with a private field `Mutex<rusqlite::Connection>`, and
    * `pub fn open(path: &std::path::Path) -> anyhow::Result<Self>`
    * `pub fn open_in_memory() -> anyhow::Result<Self>`

    Both constructors create the table. `SqliteStore` implements `PropertyStore` with the table
    and the four statements of the section "SqliteStore". The SQL text of each statement:
    * `get`: `SELECT value FROM properties WHERE key = ?1`
    * `set`: `INSERT INTO properties(key, value) VALUES(?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value`
    * `delete`: `DELETE FROM properties WHERE key = ?1`
    * `keys`: `SELECT key FROM properties WHERE key >= ?1 ORDER BY key`, then the stop in Rust.
      A row that cannot be read is an error.
  * Both stores take the lock with `lock().unwrap_or_else(PoisonError::into_inner)`, as the
    section "Locks" describes.
  * `#[cfg(test)] mod tests` with `#[allow(clippy::unwrap_used)]`. Tests use `#[tokio::test]`.
    Each case below runs against a new `MemStore` and against a new
    `SqliteStore::open_in_memory()`, through `&dyn PropertyStore`:
    1. `get` of a key that was never set returns nothing.
    2. `set` then `get` returns the value. A second `set` replaces it. An empty value comes back
       as an empty value, not as nothing.
    3. `delete` removes the key. `delete` of a missing key succeeds.
    4. `keys("ping.")` on `ping.count`, `ping.name`, `pong.count` returns the two `ping.` keys in
       sorted order, also when they were set in reverse order.
    5. `keys("a_b.")` on `a_b.x` and `axb.y` returns only `a_b.x`. `keys("a%.")` on `a%.x` and
       `abc.y` returns only `a%.x`.
    6. `keys("ping.")` on `ping.x` and `PING.y` returns only `ping.x`.
    7. `keys("")` returns all keys in sorted order.
    8. Zero byte and non-ASCII text. Set `"a\0b"` to `1` and `"a\0c"` to `2`: `get` returns `1`
       and `2`, `keys("a\0b")` is `["a\0b"]`, and `keys("a\0")` is both keys in that order. Set
       `"é.x"` and `"e.x"`: `keys("é.")` is `["é.x"]`, and `keys("")` has `"é.x"` as its last
       key.

    Each case is one helper function that takes `&dyn PropertyStore`. Each case has one test
    function per store, named `mem_<case>` and `sqlite_<case>`, so that a failure names the case.

    Two more tests, for `SqliteStore` only:
    1. Randomized comparison with `MemStore`. The numbers come from xorshift64 (shifts 13, 7 and
       17) with the start value `0x9E3779B97F4A7C15`, written in the test, with no new
       dependency. The test makes 2000 steps. Each step draws numbers in this order: the
       operation (`n % 4`: `set`, `delete`, `get`, `keys`), the length of the key or prefix
       (`n % 5`), and one number per character (`n % 8` into `a`, `A`, `b`, `_`, `%`, `.`, the
       zero character, `é`). `set` writes the step number in decimal as the value. `set` and
       `delete` do nothing when the key is empty. `get` and `keys` also run with an empty text.
       Each operation runs on both stores, and the results of each `get` and each `keys` are
       equal.
    2. Reopen: the test opens one plain `rusqlite` connection on the name
       `file:hera-store-reopen?mode=memory&cache=shared` and keeps it open to the end. It calls
       `SqliteStore::open` with that name as the path, sets a value and drops the store. It calls
       `SqliteStore::open` again and reads the value back. SQLite keeps a named shared database
       in memory while one connection is open, and `rusqlite` accepts such a name in `open`. This
       was tried with `rusqlite` 0.32 and its bundled SQLite: the value came back and no file
       appeared. The key is `ping.count` and the value is `3`. The test also checks that the
       working directory has no entry whose name starts with `file:hera-store-reopen`.
  * `SqliteStore` derives nothing. It gets a hand-written `Debug` that prints only the type name,
    because the connection has no useful `Debug` output. `rusqlite` errors pass through with `?`.
    `get` uses `prepare`, `query` and `next`.

#### 6. `crates/hera-core/src/lib.rs` (Modify)

* **Type / Scope**: Crate root.
* **Proposed Changes**: Add `pub mod store;` and `pub mod traits;`, so that T12 and the tests can
  reach them.

#### 7. `crates/hera-core/src/README.md` (Modify)

* **Type / Scope**: The README of the source directory. It lists the interface, the invariants and
  the side effects of the directory.
* **Proposed Changes**:
  * Overview: the directory holds the router and the property store. Remove the property store
    from the sentence that lists what does not exist yet.
  * Interface: add `pub mod store` and `pub mod traits` to the `lib.rs` entry. Add an entry for
    `traits.rs` with the trait and its four signatures, and an entry for `store.rs` with
    `MemStore`, `SqliteStore` and the two constructors, in the form of the existing entries.
  * Invariants: add the contract of `keys`.
  * Side Effects: the first bullet says that the directory has none outside the process. Change it:
    the router has none; `SqliteStore` reads and writes one SQLite file.

#### 8. `CHANGELOG.md` (Modify)

* **Type / Scope**: Changelog.
* **Proposed Changes**: One entry under Unreleased, Added, that starts with `` `hera-core`: `` as
  the existing entries do: the property store with a SQLite and an in-memory implementation, not
  yet connected to plugin requests.

#### 9. `ROADMAP.md` (Modify)

* **Type / Scope**: Roadmap.
* **Proposed Changes**: Tick T9.

#### 10. `docs/superpowers/plans/2026-06-26-hera-core.md` (Modify)

* **Type / Scope**: Implementation plan.
* **Proposed Changes**: Four notes, each one block quote directly under its task heading. The code
  of the plan stays as a record.
  * Under "Task 9": this design replaces the code of the task, because of the `LIKE` query and the
    unsorted result. Link to this file.
  * Under "Task 11": the constraint from "Version of SQLite shared with the Matrix client".
  * Under "Task 12": remove `<plugin_id>.` from each key that `keys` returns; send a failure
    response when a `keys` response is larger than a frame; turn each store error into a failure
    response and a log line.
  * Under "Task 16": the extra step of the manual test, from "Persistence is not tested on a real
    file".

#### 11. `README.md` (Modify)

* **Type / Scope**: Root README.
* **Proposed Changes**: Three sentences become false. System Overview: remove the property store
  from the list of parts that are not written. Global Invariants: the router performs no I/O;
  the property store is the one part of `crates/` that does. Global Side Effects: `SqliteStore`
  reads and writes one SQLite file, and nothing opens it until T12.

#### 12. `crates/README.md` (Modify)

* **Type / Scope**: Index of the crates.
* **Proposed Changes**: The line for `hera-core`: the router and the property store.

#### 13. `crates/hera-core/README.md` (Modify)

* **Type / Scope**: Index of the crate.
* **Proposed Changes**: The Overview and the line for `src`: the crate holds the router, which
  performs no effect, and the property store.

### Verification Plan

* **Compilation/Build**: `cargo build --all --all-features`
* **Unit Tests**: `cargo test --all --all-features`. The new tests fail before the code of file 5
  exists and pass after.
* **Check of the tests**: Do this once, by hand. Two changes, each undone before the next.
  1. Replace the body of `keys` of `SqliteStore` with the form of the plan: the query
     `SELECT key FROM properties WHERE key LIKE ?1 || '%'` and no check in Rust. Cases 5 and 6 and
     the randomized comparison must fail.
  2. Keep the query of this design and collect all rows, without the stop in Rust. Case 4 and the
     randomized comparison must fail.
* **Static Analysis & Linting**: `cargo fmt --all -- --check`,
  `cargo clippy --all-targets --all-features -- -D warnings`,
  `RUSTDOCFLAGS="-D rustdoc::broken_intra_doc_links" cargo doc --no-deps --all-features`,
  `npx --yes markdownlint-cli@0.50.1 '**/*.md' --ignore target`
* **Formal verification**: None for this task. The project rule asks for proofs on the framing
  code of `hera-proto` and on the router. The store is neither, and Kani cannot run SQLite. The
  randomized comparison is the check on the store half of the namespacing rule.

--------------------------------------------------------------------------------

Drafted with EGM.
