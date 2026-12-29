# hera-proto

## Overview

The crate `hera-proto`: the wire protocol between the Hera core and its plugins. It holds the
framing codec and the message types, and it does no I/O. `Cargo.toml` takes its version, edition,
Rust version and lints from the workspace.

## Subdirectories & Boundaries

- src: [src/README.md](./src/README.md) - the framing codec (`frame.rs`, with the Kani proofs) and
  the message types `Request`, `Response` and `Event` (`message.rs`).
