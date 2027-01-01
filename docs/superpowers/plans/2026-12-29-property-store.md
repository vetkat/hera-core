# The property store (T9): implementation plan

This plan belongs to the design [`property-store.md`](../../designs/property-store.md), which has the reasons.
The work of this plan is done; the file is the record of what was planned.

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

## Target Files to Create/Modify

### 1. `Cargo.toml` (Modify)

* **Type / Scope**: Workspace manifest.
* **Proposed Changes**: Add `async-trait = "0.1"` to `[workspace.dependencies]`. The trait needs it
  to be usable as `dyn PropertyStore`.

### 2. `crates/hera-core/Cargo.toml` (Modify)

* **Type / Scope**: Crate manifest.
* **Proposed Changes**: Add `async-trait.workspace = true` to `[dependencies]`. `tokio`, `rusqlite`
  and `anyhow` are already there.

### 3. `Cargo.lock` (Modify)

* **Type / Scope**: Lock file.
* **Proposed Changes**: Cargo changes it when the crate is built. Do not edit by hand.

### 4. `crates/hera-core/src/traits.rs` (Create)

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

### 5. `crates/hera-core/src/store.rs` (Create)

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
       appeared. The key is `ping.count` and the value is `3`. The test also checks that no
       file with that name exists.
  * `SqliteStore` derives nothing. It gets a hand-written `Debug` that prints only the type name,
    because the connection has no useful `Debug` output. `rusqlite` errors pass through with `?`.
    `get` uses `prepare`, `query` and `next`.

### 6. `crates/hera-core/src/lib.rs` (Modify)

* **Type / Scope**: Crate root.
* **Proposed Changes**: Add `pub mod store;` and `pub mod traits;`, so that T12 and the tests can
  reach them.

### 7. `crates/hera-core/src/README.md` (Modify)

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

### 8. `CHANGELOG.md` (Modify)

* **Type / Scope**: Changelog.
* **Proposed Changes**: One entry under Unreleased, Added, that starts with `` `hera-core`: `` as
  the existing entries do: the property store with a SQLite and an in-memory implementation, not
  yet connected to plugin requests.

### 9. `ROADMAP.md` (Modify)

* **Type / Scope**: Roadmap.
* **Proposed Changes**: Tick T9.

### 10. `docs/superpowers/plans/2026-06-26-hera-core.md` (Modify)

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

### 11. `README.md` (Modify)

* **Type / Scope**: Root README.
* **Proposed Changes**: Three sentences become false. System Overview: remove the property store
  from the list of parts that are not written. Global Invariants: the router performs no I/O;
  the property store is the one part of `crates/` that does. Global Side Effects: `SqliteStore`
  reads and writes one SQLite file, and nothing opens it until T12.

### 12. `crates/README.md` (Modify)

* **Type / Scope**: Index of the crates.
* **Proposed Changes**: The line for `hera-core`: the router and the property store.

### 13. `crates/hera-core/README.md` (Modify)

* **Type / Scope**: Index of the crate.
* **Proposed Changes**: The Overview and the line for `src`: the crate holds the router, which
  performs no effect, and the property store.

## Verification Plan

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
