# Verus proofs of the connection rules of the router

* **Author:** Vetkat, drafted by Claude
* **Status:** In Review. The code is built on the branch. The maintainer decides on the new
  dependency, the third crate and the CI job (see Open Questions).
* **Date:** 2027-01-02

--------------------------------------------------------------------------------

## Overview

The router is the part of the core that decides. Its function `decide` takes the state and one
input, changes the state, and returns the actions for the runtime. The state keeps the plugin
connections in a map, `BTreeMap<ConnId, Connection>`, where `ConnId` is `u64`.
[`proofs.md`](proofs.md) describes the router and its inputs.

Three safety rules are about that map:

* **C1.** A connection that the router asks to close is not in the map after the step, and no
  other connection goes away.
* **C2.** At most one connection has a given plugin id.
* **C3.** A step for one connection changes no other connection, and the plugin id of
  a connection does not change once it is set. One exception: a new connection with a number
  that exists replaces the old connection. The socket server gives the numbers from a counter
  that only goes up, so this does not happen in the daemon.

Kani gave no result in 12 minutes on two trial harnesses on a `BTreeMap` (Kani 0.69.0, default
settings; see [`proofs.md`](proofs.md)). Today a test checks these rules, for three connections
and two valid plugin ids. That test is the state walk,
`the_safety_rules_hold_in_every_reachable_state`.

This design moves each change of the map into one of four small functions and proves those
with Verus, for any number of connections and for plugin ids of any length. The router calls
the functions. Verus does not check the router: the state walk still checks that the router
uses them in the right way.

The maintainer asked on 2027-01-01 whether Verus can be used on the router. Two trials gave
the answer. The first, on 2027-01-01, is in Alternative A of `proofs.md`. The second, on
2027-01-02, finished the open proof, and ran inside the workspace. Its code is the crate
`crates/hera-conn` of this branch. The statements in `proofs.md` and `docs/verification.md`
that the second rule is open are out of date after this design.

### Terms

* **Verus**: a proof tool for Rust. You write what a function needs (`requires`) and what it
  promises (`ensures`). Verus proves the promise for each input, with no bound on size.
  [`formal-methods-explained.md`](../formal-methods-explained.md) has more.
* **`vstd`**: the library of Verus. It has the specifications of `BTreeMap`, `Vec` and `String`
  of the standard library.
* **Ghost code**: code that exists only for the proof. A normal build removes it.
* **The ids are apart** (`ids_apart`): no two connections that have a plugin id have the same
  one. This is C2 as a property of the map.
* **Well formed** (`btree_map_inv`): the property of a `BTreeMap` that `vstd` needs before it
  says what an operation does. It says that the map is a correct tree and that no two keys
  compare as equal.

## The Problem

1. The state walk checks C1 to C3 for three connections. The step to any number of connections
   is an argument, not a check.
2. Kani did not finish on the map.
3. A proof tool must not slow the normal work. The project builds with Rust 1.101, with strict
   lints, and with `matrix-sdk`.

## Goals

1. Each change of the set of connections, and of the fields `plugin_id` and `authed`, is in
   a function with a Verus proof: add, remove, authenticate, close.
2. Each such function keeps C2, and changes only the connections that it names.
3. The router changes the set of connections and those two fields only through these
   functions. The state walk and code review check that; Verus does not. The requests
   `subscribe`, `unsubscribe` and `command` change the subscriptions and commands of their own
   connection in the router, with no proof.
4. The normal build, the tests, the lints and the Kani job work as before.
5. A CI job runs the proofs.

## Non-Goals

* A proof of `decide` as a whole. It reads requests as `serde_json::Value`, which has no
  specifications in `vstd`.
* A type that makes it impossible for the router to break C2. See Future Improvements.
* A move of the Kani proofs to Verus.

## Open Questions

For the maintainer. The pull request stays open until these have an answer.

1. **New dependencies of the daemon.** `hera-core` now depends on `vstd`, and through it on
   five more crates of the Verus project. Two are procedural macros, which run code at build
   time. `vstd` has `unsafe` code in 9 of its 141 files. The versions are dated pre-releases
   (`0.0.0-2026-12-27-0304`). Is that acceptable for a daemon that holds encryption keys?
2. **A third crate** in the workspace, `hera-conn`.
3. **A CI job.** The job `verus` is a change under `.github/`. The maintainer wrote on pull
   request 20 that CI changes are allowed. Should the job become a required check?

## Critical User Journeys (CUJs)

### CUJ 1: A contributor breaks the check for a plugin id that is in use

* **Given** the function `claim` in `hera-conn`.
* **When** a contributor removes the search for the id, or makes the search skip a connection.
* **Then** Verus reports an error: the promise "the ids are apart" is not proved. The `verus`
  job fails. Until the job is a required check, that does not block a merge.
* **Covered by:** the mutation checks "claim without the search" and "search ignores me".

### CUJ 2: A contributor changes a plugin id in the router, not through `claim`

* **Given** the router, which Verus does not check, and the public fields of `Connection`.
* **When** a contributor writes `conn.plugin_id = …` in `router.rs`.
* **Then** no proof fails. The state walk fails if the change breaks a rule for its inputs.
* **Covered by:** the state walk, rules 2 and 8, and code review. See Risks.

## Technical Plan (Architecture)

### The crate `hera-conn`

`crates/hera-conn` holds the types of a connection and four public functions. Each has
`btree_map_inv` of the map as a precondition and as a promise.

| Function | What Verus proves |
| --- | --- |
| `connect(connections, id: ConnId)` | The map has the connection `id`, with no plugin id and not authenticated. No other connection changes. If the ids were apart, they are apart. |
| `disconnect(connections, id: ConnId)` | The map does not have `id`. No other connection changes. If the ids were apart, they are apart. |
| `claim(connections, me: ConnId, want: String) -> bool` | Needs: the ids are apart. Then they are apart after. The result is true exactly when `me` is a connection, `me` has no plugin id, and no other connection has the id `want`. On true, `me` is authenticated with the id `want`, and keeps its subscriptions and commands. On false, nothing changes. No other connection changes. |
| `forget(connections, closed: &[ConnId])` | No id in `closed` is in the map. Each other connection stays and does not change. If the ids were apart, they are apart. |

`claim` uses a private function, `plugin_id_in_use`. Verus proves that it gives true exactly
when another connection than `me` has the id.

The crate source has the exact `requires` and `ensures` of each function. They are the
definition; this table is a summary.

The types `ConnId`, `Connection` and `CommandReg` move from `hera-core::state` to `hera-conn`.
`hera-core::state` exports them again under the same names.

The specifications compare plugin ids as sequences of characters. Two `String` values have the
same characters exactly when they have the same bytes, so this agrees with the Kani proofs,
which are on bytes. No Unicode form is changed: a composed and a decomposed "é" are two ids.

### The rules, and what checks each part

| Rule | Proved by Verus | Checked by tests |
| --- | --- | --- |
| C1 | `forget` removes each id that it gets, and only those. | `decide` gives `forget` the id of each `CloseConnection` action: state walk, rule 1. |
| C2 | Each of the four functions keeps the ids apart. A new map has them apart. | The router changes the map only through the four functions: state walk, rule 2, and review. |
| C3 | Each function changes only the connection that it names. `claim` refuses a connection that has an id. | `decide` gives the right connection number, and `subscribe`, `unsubscribe` and `command` change only their own connection: state walk, rules 5 and 8. Rule 5 checks each request, of an authenticated connection too. |

### How `decide` uses the functions

* `PluginConnected(id)` calls `connect`. `PluginDisconnected(id)` calls `disconnect`.
* `decide_hello` checks the token and the plugin id, then calls `claim`. On false it closes
  the connection.
* After each step, `forget_closed` in `router.rs` collects the ids of the `CloseConnection`
  actions into a list and calls `forget`. This collection is the logic that stays without
  a proof.

Differences to the code before, none of which a plugin can see:

1. If `claim` gets a connection that does not exist, the router now closes it. Before, it
   replied "ok". `decide_request` drops a request of an unknown connection before this point,
   so the case cannot happen.
2. `claim` refuses a connection that has a plugin id. `decide_request` sends a second `hello`
   to another branch before this point, so this case cannot happen either.
3. A refused second connection now costs one copy of the plugin id, and the search looks at
   each connection. There are at most 64 connections.

### What is trusted and not proved

* **The preconditions at the call from the router.** Verus does not check a precondition when
  code outside a `verus!` block calls the function. The router must give a map that is well
  formed and has the ids apart. The map is well formed because only safe Rust builds it, and
  `unsafe` is forbidden in the workspace. The ids are apart as long as the router changes the
  map only through the four functions.
* **The specifications of `vstd`** for `BTreeMap`, iterators and `String`. They are axioms:
  Verus takes them as true.
* **The toolchains.** Verus reads the standard library of Rust 1.100.1. The daemon is built
  with 1.101.
* **The macro.** The shipped code is what the `verus!` macro leaves in a normal build.

### How one source serves two builds

* The verified code is in a `verus! { … }` block. In a normal build the macro removes the
  specifications and the ghost code, and plain Rust is left.
* The crate depends on `vstd = "=0.0.0-2026-12-27-0304"` from crates.io. This version belongs
  to the Verus release 0.2026.12.27.fb52791. The two must change together, in one pull request.
* `cargo verus verify -p hera-conn` runs the proofs. Verus sets its own toolchain through the
  variable `RUSTUP_TOOLCHAIN`, so the file `rust-toolchain.toml` of the repository does not
  apply to it.
* The crate states `rust-version = "1.100"`. Cargo with Rust 1.100.1 refuses to build a crate
  that states 1.101, and the workspace states 1.101 for the other crates.
* An import that exists only for proofs has the attribute `#[cfg(verus_only)]`. Verus sets
  that flag. The workspace manifest declares it, so that the compiler does not warn.

Measured on 2027-01-02, on the machine of the author, in a container with Rust 1.100.1:

* `cargo verus verify -p hera-conn`: "15 verified, 0 errors", in about 40 seconds with a cold
  cache. About 30 seconds are for `vstd`.
* The normal build, the linter with `-D warnings`, the doc build and the 125 + 15 tests pass
  on Rust 1.101. The linter reads code inside the `verus!` block: a trial `unwrap()` there
  was refused.
* The Kani job builds `vstd` too. `cargo kani -p hera-core`: 8 of 8 harnesses, 2 min 43 s.
* Twelve mutation checks. Each made Verus report an error. The plan lists them.

### Why a crate of its own

Verus verifies a whole crate. `hera-core` states Rust 1.101 and Verus runs on 1.100.1, so Verus
cannot build `hera-core` at all. `hera-proto` uses `serde_json`. A crate with `vstd` as its one
dependency keeps the proof run short.

### CI

A new job `verus` in `.github/workflows/verify.yml`:

1. Download the Verus release for Linux at the pinned version, and check its SHA-256.
2. Install the Rust toolchain of that release.
3. Fail if the source of `hera-conn` has `assume`, `admit`, `axiom fn`, `external` or
   `verifier::`. Each of them can tell Verus to take a statement as true with no proof.
4. Run `cargo verus verify -p hera-conn --locked`. Fail on an error, or if the result line of
   `hera-conn` does not say "15 verified, 0 errors".

The job has a time limit of 15 minutes. It runs on each push to `main` and `dev` and on each
pull request, as the `kani` job does. The download on each run is simpler than an image; an
image is the next step if the download gives trouble.

To run the proofs on your machine, `docs/verification.md` has the commands.

### Rollback

Remove the `verus!` wrapper and the specifications from `hera-conn`, and the dependency on
`vstd`. The plain Rust that is left is the code that runs today.

## Alternatives Considered

### Alternative A: Keep the state walk only

* **Pros:** no new tool and no new dependency.
* **Cons:** three connections, not any number.
* **Reason for Rejection:** not rejected. It is the fallback if the maintainer says no to
  Open Question 1. Risks has the lasting cost of Verus.

### Alternative B: Verus inside `hera-core`

* **Cons:** cargo on the Verus toolchain refuses `hera-core`, which states Rust 1.101.
* **Reason for Rejection:** it does not build.

### Alternative C: A proof of a model, not of the code

* **Cons:** the proof is then about a copy of the logic.
* **Reason for Rejection:** the trial shows that the real code can be proved.

### Alternative D: `vstd` only when Verus runs

Keep the macros in the normal build and leave `vstd` out of it.

* **Pros:** no `vstd` code in the daemon.
* **Cons:** not tried. The `verus!` macro is exported by `vstd`.
* **Reason for Rejection:** not rejected: a later step, if Open Question 1 asks for it.

## Risks & Mitigations

* **The router changes the map and does not use the four functions.** No proof sees it.
  *Mitigation:* the state walk, rules 2 and 8, and review. Future Improvements has a type that
  closes this gap.
* **Verus or `vstd` changes and a proof breaks.** Verus has a release each week and no stable
  version. *Mitigation:* the release, its checksum and `vstd` are pinned. An update is a pull
  request of its own.
* **The `verus` job is red and nobody sees it**, while it is not a required check. A change of
  `Cargo.lock` by another pull request can cause that: the workspace has one lock file, and
  a new version of a shared crate can need a newer Rust than Verus has. *Mitigation:* the job
  runs on each push and uses `--locked`. Open Question 3 asks to make it required.
* **The Verus toolchain is behind or ahead of the workspace.** Behind: `hera-conn` cannot use
  a new language feature. Ahead: an update of Verus waits for an update of the workspace.
  *Mitigation:* the crate is small and uses plain code.
* **Each new field of `Connection` must be a type that Verus accepts.** *Mitigation:* Verus
  has a way to declare a type that it cannot read (`external_type_specification`).
* **A reader takes the proof for more than it is.** *Mitigation:* the table of rules above,
  and the same in `docs/verification.md`.

## Additional Resources

* [`proofs.md`](proofs.md): the Kani proofs and the state walk.
* The Verus guide: <https://verus-lang.github.io/verus/guide/>

## Future Improvements

* A type `Connections` with a private map, and the four functions as its only way to change
  it, with `btree_map_inv` and `ids_apart` as a type invariant. Then no precondition crosses
  from the router, and the first risk goes away. Private fields alone are not enough: a copy
  of a connection with `clone` would still break C2.
* Move the four Kani proofs with a bound on length to Verus.
* An image for the `verus` job, as the `kani` job has.

--------------------------------------------------------------------------------

## Detailed Implementation Plan

The plan is in
[`2027-01-02-verus-connections.md`](../superpowers/plans/2027-01-02-verus-connections.md).
