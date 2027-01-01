# hera-core

Hera Matrix bot — core.

[![ci](https://github.com/vetkat/hera-core/actions/workflows/ci.yml/badge.svg)](https://github.com/vetkat/hera-core/actions/workflows/ci.yml)
[![verify](https://github.com/vetkat/hera-core/actions/workflows/verify.yml/badge.svg)](https://github.com/vetkat/hera-core/actions/workflows/verify.yml)

**Documentation:** <https://vetkat.github.io/hera-core/>, the rustdoc of both crates. It includes the
[verification status](https://vetkat.github.io/hera-core/hera_proto/verification/) of the proofs and a
[guide to Kani and Verus](https://vetkat.github.io/hera-core/hera_proto/formal_methods/).

**Project:** [ROADMAP.md](ROADMAP.md) lists the planned work, [CHANGELOG.md](CHANGELOG.md) the
finished work, and [docs/versioning.md](docs/versioning.md) the version rules.

The `verify` badge is the formal-verification gate: Kani on the `hera-proto` framing codec and the
safety rules of `hera-core`, and Verus on the connection steps of `hera-conn`. Each
run renders a per-proof report on its Actions page. See [`docs/verification.md`](docs/verification.md).

## System Overview

Hera is a Matrix bot with a small core and plugins in any language. A plugin connects to the core
and sends requests in the wire protocol of `hera-proto`. The router in `hera-core` takes each
plugin request and each Matrix event, and returns a list of actions. A runtime performs the
actions. The property store keeps the state of plugins. The plugin socket accepts the connections
of plugins. The Matrix transport is one device of the Matrix account of the bot. The runtime
is not written yet; [ROADMAP.md](ROADMAP.md) lists it and the rest as T12 to T16.

Each directory with source code has a `README.md` with its interface, its invariants and its side
effects.

## Subdirectories & System Boundaries

- crates: [crates/README.md](./crates/README.md) - the two crates of the workspace, `hera-proto`
  (wire protocol) and `hera-core` (router, property store and plugin socket).
- tools: [tools/README.md](./tools/README.md) - the bash scripts that check the version, the
  changelog and the title of a pull request.
- docs: design rules, the versioning rules and the verification guide. It holds no source code.

## Global Invariants

- The router performs no I/O. It returns each effect as an `Action`. The property store and the
  plugin socket are the parts of `crates/` that do I/O.
- No `unsafe`, and no `unwrap`, `expect`, `panic!`, `todo!` or `unimplemented!` outside tests. The
  workspace lints in `Cargo.toml` enforce this.
- A plugin reaches only the property keys that start with its own plugin id and a dot.
- A command with `admin_only` is not sent to a plugin when the sender is not an admin.
- The version in `[workspace.package]` of `Cargo.toml` is the only source of the version.

## Global Side Effects

- `SqliteStore` reads and writes one SQLite file. Nothing opens it until the runtime (T12)
  exists.
- `SocketServer` accepts TCP connections, reads and writes them, starts one task for each, and
  writes log lines. Nothing starts it until the runtime (T12) exists.
- `MatrixClient` talks to the Matrix homeserver over HTTPS, and keeps the keys of its device as
  encrypted SQLite files in its store directory. Nothing starts it until the runtime (T12)
  exists.
- The scripts in `tools/` read `Cargo.toml`, `CHANGELOG.md` and the crate manifests, and write no
  files.

## System Verification

- Run: `cargo test --all --all-features`
- Run: `cargo clippy --all-targets --all-features -- -D warnings`
- Run: `cargo kani -p hera-proto -p hera-core`
