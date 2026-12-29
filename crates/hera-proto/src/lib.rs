//! Hera wire protocol: DaZeus-style `[ascii-size]{json}` framing + Matrix-native messages.
//!
//! Pure — no I/O. The framing core ([`frame::frame_bounds`]) is **formally verified with Kani**:
//! see the [`verification`] page for what is proven and how to run it, and [`formal_methods`] for a
//! plain-language guide to how Kani and Verus work.
//!
//! - [`frame`] — the `[ascii-size]{json}` framing codec (Kani-verified).
//! - [`message`] — `Request` / `Response` / `Event` wire types.
//!
//! See also the design spec and plan under `docs/superpowers/` in the repository.
#![deny(missing_docs)]

/// The `[ascii-size]{json}` framing codec (Kani-verified).
pub mod frame;
/// `Request` / `Response` / `Event` wire message types.
pub mod message;

/// **Formal verification status** — what the Kani proofs guarantee about the framing codec, why the
/// proofs target the allocation-free core, how to run them, and the Verus roadmap.
///
/// Rendered from `docs/verification.md`.
#[doc = include_str!("../../../docs/verification.md")]
pub mod verification {}

/// **How Kani and Verus work** — a plain-language guide to the two formal-methods tools Hera uses:
/// bounded model checking vs. deductive proof, when to use which, and how Hera applies them.
///
/// Rendered from `docs/formal-methods-explained.md`.
#[doc = include_str!("../../../docs/formal-methods-explained.md")]
pub mod formal_methods {}
