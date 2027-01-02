//! The plugin SDK of Hera for Rust.
//!
//! A plugin is a separate program that connects to the core of the bot over TCP. This crate
//! does the wire protocol: the frames, the JSON and the order of the parameters.
//!
//! # A plugin
//!
//! ```no_run
//! use hera_rs::{CommandOptions, Connector, Error, Hello, Plugin, PluginEvent};
//! use tokio::net::TcpStream;
//!
//! /// Works on one connection until it ends.
//! async fn serve(plugin: &mut Plugin<TcpStream>) -> Result<(), Error> {
//!     // The commands and the subscriptions belong to a connection: set them each time.
//!     plugin.register_command("ping", &CommandOptions::default()).await?;
//!     loop {
//!         if let PluginEvent::Command { room, event_id, .. } = plugin.next_event().await? {
//!             match plugin.reply(&room, &event_id, "pong").await {
//!                 // The queue of the core is full. This answer is not worth a second try.
//!                 Err(error) if error.is_busy() => {}
//!                 other => other?,
//!             }
//!         }
//!     }
//! }
//!
//! # async fn example() -> Result<(), Error> {
//! let addr = "127.0.0.1:7878";
//! let hello = Hello::new("the plugin token of the core", "ping", "1.0");
//! // The first connection: a wrong token gives an error here, at once.
//! let mut plugin = hera_rs::connect(addr, &hello).await?;
//! let mut connector = Connector::new(addr, hello);
//! loop {
//!     if let Err(error) = serve(&mut plugin).await {
//!         eprintln!("the connection to the core ended: {error}");
//!     }
//!     // `reconnect` drops the old client first: the core refuses a second connection of
//!     // a plugin id.
//!     plugin = connector.reconnect(plugin).await;
//! }
//! # }
//! ```
//!
//! # What to know
//!
//! - **One request at a time.** Each method of [`Plugin`] sends a request and waits for its
//!   response. An event that arrives first waits for [`Plugin::next_event`], in order.
//! - **`Ok` from a send is not a receipt.** For [`Plugin::message`] and the other methods that
//!   send to a room, `Ok` means that the send is in the queue of the core. It does not mean
//!   that the message reached the room.
//! - **`busy`.** When 64 sends wait in the core, a send and [`Plugin::members`] fail, and
//!   [`Error::is_busy`] is true. The plugin decides if it sends again later.
//! - **A call that the plugin cancels ends the client.** If a time limit ends a call that sends a
//!   request, the response can still arrive later. So the client then refuses each request
//!   with [`Error::Unusable`]. [`Plugin::next_event`] is the exception: the plugin can cancel
//!   it with no loss, so it works in `tokio::select!`.
//! - **After an error for which [`Error::is_fatal`] is true**, give the client to
//!   [`Connector::reconnect`].
//! - **A refused hello has no reason.** The core closes the connection and says nothing.
//!   [`Error::Refused`] lists the causes.
//! - **Events of a newer core.** [`PluginEvent::Other`] holds an event that this crate does
//!   not know, and [`Plugin::request`] sends a request that this crate does not know.
//! - **Logs.** A [`Connector`] reports each failed try with a `tracing` warning. A plugin
//!   with no `tracing` subscriber does not see them.
//!
//! The design is `docs/designs/plugin-sdk.md` in the repository.
#![deny(missing_docs)]

mod backoff;
mod client;
mod connect;
mod error;
mod event;
#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod testing;
mod wire;

pub use backoff::retry_delay;
pub use client::{Hello, Plugin, MAX_PENDING_BYTES};
pub use connect::{connect, Connector};
pub use error::Error;
pub use event::PluginEvent;
pub use wire::CommandOptions;
