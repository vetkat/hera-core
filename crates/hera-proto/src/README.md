# hera-proto source

## Overview

The wire protocol between the Hera core and its plugins. `frame.rs` holds the framing codec: one
frame is an ASCII decimal byte count followed by a JSON object, for example `7{"a":1}`. `message.rs`
holds the message types that travel in a frame. `lib.rs` declares the modules and two empty modules
that only carry documentation. The crate does no I/O.

## Interface

`lib.rs`

- `pub mod frame`, `pub mod message`.
- `pub mod verification {}` and `pub mod formal_methods {}`: empty. Their rustdoc comes from
  `docs/verification.md` and `docs/formal-methods-explained.md` through `include_str!`.
- The crate root re-exports nothing. Callers use `hera_proto::frame::…` and `hera_proto::message::…`.

`frame.rs`

- `pub const MAX_FRAME: usize = 1024 * 1024`
- `pub enum FrameError { Unexpected(u8), Oversize, NotUtf8 }`
- `pub fn encode_frame(json: &str) -> Vec<u8>`
- `pub fn frame_bounds(buf: &[u8]) -> Result<Option<(usize, usize)>, FrameError>`
- `pub fn decode_frame(buf: &[u8]) -> Result<Option<(String, usize)>, FrameError>`

`message.rs`

- `pub struct Request { pub action: String, pub params: Vec<Value> }`
- `pub struct Response { pub did: Option<String>, pub success: bool, pub error: Option<String>, pub result: Map<String, Value> }`
- `Response::ok(did: &str) -> Self`, `Response::fail(did: &str, error: &str) -> Self`,
  `Response::with(self, k: &str, v: Value) -> Self`
- `pub struct Event { pub event: String, pub params: Vec<Value> }`
- `pub fn encode_response(r: &Response) -> Result<Vec<u8>, serde_json::Error>`
- `pub fn encode_event(e: &Event) -> Result<Vec<u8>, serde_json::Error>`

## Invariants

Framing (`frame.rs`):

- `frame_bounds` skips leading `\n` and `\r` bytes. They count toward the consumed length.
- After those bytes, a frame needs at least one ASCII digit and then `{`. Any other byte gives
  `Err(Unexpected(byte))`.
- A declared size above `MAX_FRAME` (1 MiB), or one that does not fit in `usize`, gives
  `Err(Oversize)`. A size of exactly `MAX_FRAME` is accepted.
- An incomplete frame gives `Ok(None)`. On `Ok(Some((start, end)))`, `end <= buf.len()`,
  `buf[start..end]` is the payload and `end` is the number of bytes consumed.
- `decode_frame` requires a UTF-8 payload, else `Err(NotUtf8)`.
- `encode_frame` writes `json.len()`, the length in bytes, as the size.

Proved with Kani (`frame.rs`, module `proofs`, built only with `cfg(kani)`). All seven harnesses
call `frame_bounds`:

- `bounds_locates_payload`, `encode_then_bounds_roundtrips`, `split_ignores_trailing`,
  `strict_prefix_is_none`, `leading_nondigit_errs`, `oversize_is_rejected`: each checks one of the
  rules above on a small input.
- `bounds_never_panics`: `frame_bounds` does not panic on any input of 8 bytes.

Messages (`message.rs`):

- A `Request` reads its action from the key `do` or `get` and always writes `do`. A missing
  `params` becomes an empty list.
- A `Response` leaves out `did` and `error` when they are `None`, and writes the entries of
  `result` at the top level of the object.
- `Response::ok` sets `success = true` and no error. `Response::fail` sets `success = false` and an
  error. The fields are public, so the type does not enforce this pairing.

Lints:

- `#![deny(missing_docs)]` in `lib.rs`: every public item has a doc comment.
- The workspace lints in the root `Cargo.toml` forbid `unsafe` and deny `unwrap`, `expect`,
  `panic!`, `todo!` and `unimplemented!`.

Known limits. The code does not check these:

- `encode_frame` does not check `MAX_FRAME` and does not check that the text starts with `{`. It
  can write a frame that `frame_bounds` refuses.
- Decoding checks only the first byte `{` of the payload. It does not check that the payload is
  JSON. A declared size of `0` followed by `{` gives an empty payload.
- `Oversize` is reported only when the `{` after the digits has arrived. A buffer that holds only
  digits gives `Ok(None)`, whatever its length. The plugin socket of `hera-core` ends a connection
  that sends more than 32 bytes with no `{`.
- `Response::with` accepts the keys `did`, `success` and `error`, which are also fields of the
  struct.
- No harness covers `decode_frame` or `message.rs`.

## Side Effects

- None. No I/O, no global state, no clock and no logging.
- The functions that return `Vec<u8>` or `String` allocate.
- `include_str!` in `lib.rs` reads two files from `docs/` when the crate is compiled.

## Verification

- Run: `cargo test -p hera-proto`
- Run the proofs: `cargo kani -p hera-proto` (see [docs/verification.md](../../../docs/verification.md))
