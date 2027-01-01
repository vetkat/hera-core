//! Hera core daemon: Matrix transport, plugin socket server, KV property store, and the pure
//! command/event router.
//!
//! The heart is the pure decision function in [`router`] —
//! `decide(&mut RouterState, Input) -> Vec<Action>` — which performs **no I/O**; all effects sit
//! behind injected traits (SUPER). Its safety invariants (property-key namespacing, admin gating)
//! are slated for formal verification once the router logic lands — see the `hera-proto` crate's
//! verification docs for the approach already applied to the framing codec.
#![deny(missing_docs)]
// The futures of `matrix-sdk` are deep types. To prove that one is `Send`, which a task needs, the
// compiler needs more than its default limit.
#![recursion_limit = "256"]

/// Effects the router emits for the host to perform.
pub mod action;
/// Events fed into the router.
pub mod input;
/// The Matrix transport: the rules for events and actions, and the client on `matrix-sdk`.
pub mod matrix;
/// The pure command/event decision function.
pub mod router;
/// The plugin socket: the TCP server that plugins connect to.
pub mod socket;
/// The router's mutable state types.
pub mod state;
/// The property store: a SQLite implementation and an in-memory one.
pub mod store;
/// The effect traits that the runtime performs actions through.
pub mod traits;
