//! The plugin SDK of Hera for Rust.
#![deny(missing_docs)]

mod backoff;
mod client;
mod error;
mod event;
#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod testing;
mod wire;

pub use backoff::retry_delay;
pub use client::{Hello, Plugin, MAX_PENDING_BYTES};
pub use error::Error;
pub use event::PluginEvent;
pub use wire::CommandOptions;
