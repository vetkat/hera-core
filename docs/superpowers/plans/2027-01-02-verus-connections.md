# Verus proofs of the connection rules: implementation plan

This plan belongs to the design
[`verus-connections.md`](../../designs/verus-connections.md), which has the reasons.

## Target files

1. `crates/hera-conn/Cargo.toml`, `crates/hera-conn/src/lib.rs`, `crates/hera-conn/README.md`
   (new), with one `verus!` block that holds:
   * the types `ConnId`, `CommandReg` and `Connection`
   * the specifications `has_id`, `ids_apart` and `in_use`
   * the functions `connect`, `disconnect`, `claim`, `forget` and the private
     `plugin_id_in_use`
2. `Cargo.toml`: the new member, and `cfg(verus_only)` in the list of known flags.
3. `crates/hera-core/Cargo.toml`: the dependency on `hera-conn`.
4. `crates/hera-core/src/state.rs`: export the three types from `hera-conn`.
5. `crates/hera-core/src/router.rs`: `decide` calls `connect` and `disconnect`.
   `decide_hello` calls `claim`. `forget_closed` collects the ids and calls `forget`. The local
   `plugin_id_in_use` goes away.
6. `.github/workflows/verify.yml`: the job `verus`.
7. `docs/verification.md`, `docs/formal-methods-explained.md`, `CLAUDE.md` (the line on
   Verus), `README.md`, `ROADMAP.md`, `crates/hera-core/src/README.md`, `docs/designs/proofs.md`
   (a pointer from Alternative A).

## Steps

1. Write the crate and get "0 errors" from `cargo verus verify -p hera-conn`.
2. Run the mutation checks below. Each must make Verus report an error.
3. Change `hera-core` to use the crate. Each existing test passes with no change to it.
4. Run the Kani proofs of `hera-core` with the new dependency.
5. Add the CI job and the documents.

## The mutation checks

| Change | Function |
| --- | --- |
| The search does not skip `me`. | `plugin_id_in_use` |
| The search never finds an id. | `plugin_id_in_use` |
| No search before the id is set. | `claim` |
| A connection that has an id gets a new one. | `claim` |
| `authed` is not set. | `claim` |
| Nothing is removed. | `forget` |
| The whole map is cleared. | `forget` |
| The new connection has a plugin id. | `connect` |
| Nothing is removed. | `disconnect` |

The author ran three more on the first form of the trial. They were an insert with no check,
no `remove` in the loop of `forget`, and a search that sets its result to false.

## Verification plan

* `cargo test --all --all-features`: 125 + 15 pass.
* `cargo fmt`, `cargo clippy -D warnings`, `cargo doc`: clean on Rust 1.101.
* `cargo verus verify -p hera-conn`: 15 verified, 0 errors.
* `cargo kani -p hera-proto -p hera-core`: 19 harnesses.
