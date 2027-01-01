# crates

## Overview

The member crates of the Cargo workspace. The root `Cargo.toml` sets the version, the edition, the
Rust version, the dependency versions and the lints for both.

## Subdirectories & Boundaries

- hera-proto: [hera-proto/README.md](./hera-proto/README.md) - the wire protocol between the core
  and its plugins: the framing codec and the message types. No I/O.
- hera-core: [hera-core/README.md](./hera-core/README.md) - the router of the bot, the
  property store, the plugin socket and the Matrix transport. It depends on `hera-proto`.
