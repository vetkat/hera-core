# hera-core

The core of the Hera Matrix bot.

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
actions.

The property store keeps the state of plugins. The plugin socket accepts the connections of
plugins. The Matrix transport is one device of the Matrix account of the bot. The binary `hera`
runs all of this, and [Run the bot](#run-the-bot) says how. [ROADMAP.md](ROADMAP.md) lists the
tasks that are left, T13 to T16.

## Run the bot

```sh
cargo run --release --bin hera
```

The bot reads its configuration from environment variables. It ends with code 2 when the
configuration is not valid, and with code 1 when a part cannot start or stops.

| Variable | Needed | Meaning |
| --- | --- | --- |
| `HERA_HOMESERVER_URL` | yes | The URL of the homeserver. |
| `HERA_USER_ID` | yes | The Matrix id of the bot. |
| `HERA_DEVICE_ID` | yes | The device id of the manual login. |
| `HERA_ACCESS_TOKEN` | yes | The access token of the manual login. |
| `HERA_STORE_DIR` | yes | The directory of the encrypted store of the Matrix client. |
| `HERA_STORE_PASSPHRASE` | yes | The passphrase of that store. |
| `HERA_RECOVERY_KEY` | no | The recovery key of the account. |
| `HERA_PLUGIN_TOKEN` | yes | The token that a plugin gives in `hello`: 32 to 1024 printable ASCII characters, with no space, quote or backslash. |
| `HERA_PROPERTY_DB` | yes | The path of the SQLite file of the property store. |
| `HERA_LISTEN_ADDR` | no | The address for plugins. Default `127.0.0.1:7878`. The plugin protocol has no encryption. |
| `HERA_ADMINS` | no | The Matrix ids of the admins, with commas between them. |
| `HERA_ROOMS` | no | The room ids of the rooms that the bot works in, with commas between them. With no room, the bot does nothing. |
| `HERA_COMMAND_PREFIX` | no | Default `!`. An empty value turns commands off. |
| `RUST_LOG` | no | The log level. Default `info`. |

[The design of the runtime](docs/designs/runtime.md) has the rules for each variable.

Each directory with source code has a `README.md` with its interface, its invariants and its side
effects.

## Subdirectories & System Boundaries

- crates: [crates/README.md](./crates/README.md) - the five crates of the workspace: `hera-proto`
  (wire protocol), `hera-conn` (the map of connections), `hera-core` (router, property store,
  plugin socket and the binary `hera`), `hera-rs` (the plugin SDK for Rust) and
  `hera-plugin-ping` (the reference plugin).
- tools: [tools/README.md](./tools/README.md) - the checks of the version, the changelog, the
  title of a pull request and the text. Also the test that runs the images against a
  homeserver.
- deploy: [deploy/README.md](./deploy/README.md) - example manifests for Kubernetes.
- docs: design rules, the versioning rules, the verification guide and the runbook for the
  first start. It holds no source code.

## Global Invariants

- The router performs no I/O. It returns each effect as an `Action`. The property store and the
  plugin socket are the parts of `crates/` that do I/O.
- No `unsafe`, and no `unwrap`, `expect`, `panic!`, `todo!` or `unimplemented!` outside tests. The
  workspace lints in `Cargo.toml` enforce this.
- A plugin reaches only the property keys that start with its own plugin id and a dot.
- A command with `admin_only` is not sent to a plugin when the sender is not an admin.
- The version in `[workspace.package]` of `Cargo.toml` is the only source of the version.

## Global Side Effects

- `SqliteStore` reads and writes one SQLite file. The binary `hera` opens it.
- `SocketServer` accepts TCP connections, reads and writes them, starts one task for each, and
  writes log lines. The binary `hera` starts it.
- `MatrixClient` talks to the Matrix homeserver over HTTPS, and keeps the keys of its device as
  encrypted SQLite files in its store directory. The binary `hera` starts it.
- The scripts in `tools/` read `Cargo.toml`, `CHANGELOG.md` and the crate manifests, and write no
  files.

## System Verification

- Run: `cargo test --all --all-features`
- Run: `cargo clippy --all-targets --all-features -- -D warnings`
- Run: `cargo kani -p hera-proto -p hera-core -p hera-rs`
