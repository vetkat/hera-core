//! The wire protocol of Hera: frames of the form `[ascii-size]{json}`, in the style of DaZeus,
//! and the messages in them.
//!
//! The crate does no I/O.
//!
//! - [`frame`] is the framing codec. Kani proves its core, [`frame::frame_bounds`].
//! - [`message`] has the wire types `Request`, `Response` and `Event`.
//!
//! Two pages come from the documents of the repository:
//!
//! - [`verification`] lists what is proved in both crates and how to run the proofs.
//! - [`formal_methods`] explains how Kani and Verus work.
//!
//! The designs and plans are in `docs/designs/` and `docs/superpowers/` in the repository.
#![deny(missing_docs)]

/// The framing codec for `[ascii-size]{json}` frames. Kani proves its core.
pub mod frame;
/// The wire types `Request`, `Response` and `Event`.
pub mod message;

/// What is proved: the Kani proofs of the codec and of `hera-core`, the rules that only tests
/// check, how to run the proofs, and the plan for Verus.
///
/// The text is `docs/verification.md`.
#[doc = include_str!("../../../docs/verification.md")]
pub mod verification {}

/// How Kani and Verus work: what each tool does, how they differ, and where Hera uses them.
///
/// The text is `docs/formal-methods-explained.md`.
#[doc = include_str!("../../../docs/formal-methods-explained.md")]
pub mod formal_methods {}
