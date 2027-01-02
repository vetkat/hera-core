# crates

## Overview

The member crates of the Cargo workspace. The root `Cargo.toml` sets the version, the edition, the
Rust version, the dependency versions and the lints for all of them.

## Subdirectories & Boundaries

- hera-proto: [hera-proto/README.md](./hera-proto/README.md) - the wire protocol between the core
  and its plugins: the framing codec and the message types. No I/O.
- hera-core: [hera-core/README.md](./hera-core/README.md) - the router of the bot, the
  property store, the plugin socket and the Matrix transport. It depends on `hera-proto`
  and `hera-conn`.
- hera-conn: [hera-conn/README.md](./hera-conn/README.md) - the connections of the router and
  the steps on the map of connections, with Verus proofs.
- hera-rs: [hera-rs/README.md](./hera-rs/README.md) - the plugin SDK for Rust. A plugin uses
  it to connect to the core. It depends on `hera-proto` and not on `hera-core`.
- hera-plugin-ping: [hera-plugin-ping/README.md](./hera-plugin-ping/README.md) - the reference
  plugin. It answers the command `ping` with `pong`, and it is the example for a new plugin.
