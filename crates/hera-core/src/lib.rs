//! The core of Hera, a bot for Matrix. Plugins are separate processes that connect to the core.
//!
//! The crate has four parts, and a runtime that joins them:
//!
//! - [`router`] decides. `decide(&mut RouterState, Input) -> Vec<Action>` takes the state and one
//!   input, changes the state, and returns the actions for the runtime. It does no I/O.
//! - [`socket`] is the TCP server that plugins connect to.
//! - [`matrix`] is the Matrix transport, on `matrix-sdk`.
//! - [`store`] is the property store: a key-value store for plugins, on SQLite.
//!
//! - [`runtime`] is the loop: it calls `decide` for each input and performs each action.
//!   [`config`] reads the configuration from environment variables. The binary `hera` builds
//!   the real parts and runs the loop.
//!
//! The effects are behind the traits in [`traits`]. The binary gives the real implementations,
//! and the tests give implementations in memory.
//!
//! # The checks of the safety rules
//!
//! Kani proves the rules that fit in a small function:
//!
//! - the token rule of `hello`
//! - the key namespace of a plugin
//! - the admin gate
//! - the size rule of the first frame
//! - the age rule for events
//! - the rule for link events
//!
//! A test runs `decide` in each state that a fixed list of inputs can reach, and checks ten
//! rules after each step. It is a test and no proof.
//!
//! Verus proves the steps on the map of connections, in the crate `hera_conn`: connect,
//! disconnect, the claim of a plugin id in `hello`, and the removal of closed connections.
//!
//! The `hera-proto` crate has the page with the list of each rule and its check
//! (`hera_proto::verification`), and a guide to the proof tools (`hera_proto::formal_methods`).
#![deny(missing_docs)]
// The futures of `matrix-sdk` are deep types. To prove that one is `Send`, which a task needs, the
// compiler needs more than its default limit.
#![recursion_limit = "256"]

/// The actions that the router returns for the runtime to run.
pub mod action;
/// The configuration of the bot, from environment variables.
pub mod config;
/// The inputs of the router.
pub mod input;
/// The Matrix transport: the rules for events and actions, and the client on `matrix-sdk`.
pub mod matrix;
#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod ping_tests;
/// The router: the function `decide`, which does no I/O.
pub mod router;
/// The runtime: the loop that calls the router and performs its actions.
pub mod runtime;
#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod sdk_tests;
/// The plugin socket: the TCP server that plugins connect to.
pub mod socket;
/// The state of the router.
pub mod state;
/// The property store: a SQLite implementation and an in-memory one.
pub mod store;
/// The effect traits that the runtime performs actions through.
pub mod traits;
