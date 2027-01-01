# hera-core

## Overview

The crate `hera-core`: the core of the Hera bot. For now it holds the router, which decides what to
do with each plugin request and each Matrix event and performs no effect itself, the property
store, which keeps the state of plugins in SQLite, and the plugin socket, the TCP server that
plugins connect to. It depends on the
sibling crate [hera-proto](../hera-proto/README.md) for the message types. `Cargo.toml` takes its
version, edition, Rust version and lints from the workspace.

## Subdirectories & Boundaries

- src: [src/README.md](./src/README.md) - the router function `decide`, the router state, the
  `Input` and `Action` types, the property store (`PropertyStore`, `SqliteStore`, `MemStore`) and
  the plugin socket (`PluginSocket`, `SocketServer`, `Writers`).
