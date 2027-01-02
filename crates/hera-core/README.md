# hera-core

## Overview

The crate `hera-core`: the core of the Hera bot. For now it holds four parts:

- The router. It decides what to do with each plugin request and each Matrix event, and it
  performs no effect itself.
- The property store. It keeps the state of plugins in SQLite.
- The plugin socket. It is the TCP server that plugins connect to.
- The Matrix transport. It is one device of the Matrix account of the bot.

The crate depends on the sibling crate [hera-proto](../hera-proto/README.md) for the message
types. `Cargo.toml` takes its version, edition, Rust version and lints from the workspace.

## Subdirectories & Boundaries

- src: [src/README.md](./src/README.md) - the router function `decide`, the router state and
  the `Input` and `Action` types. Also the property store (`PropertyStore`, `SqliteStore`,
  `MemStore`), the plugin socket (`PluginSocket`, `SocketServer`, `Writers`) and the Matrix
  transport (`MatrixTransport`, `MatrixClient`, `MatrixConfig`, `FakeMatrix`).
