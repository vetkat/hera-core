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
- A declared size above `MAX_FRAME` (1 MiB) gives `Err(Oversize)`. A size of exactly `MAX_FRAME`
  is fine. A size of more than `MAX_SIZE_DIGITS` (7) digits gives `Err(Oversize)` at the
  eighth digit, also when no `{` arrived yet and also when the digits are zeros. So a buffer
  that gives `Ok(None)` holds at most 7 digits, or the start of a frame of a known size.
- A declared size of 0 gives `Err(Empty)`. The size 1 is fine, and its payload is `{`.
- An incomplete frame gives `Ok(None)`. On `Ok(Some((start, end)))`, `end <= buf.len()`,
  `buf[start..end]` is the payload and `end` is the number of bytes consumed.
- `decode_frame` requires a UTF-8 payload, else `Err(NotUtf8)`.
- `encode_frame` writes `json.len()`, the length in bytes, as the size. It refuses an empty text
  (`Empty`), a text that does not start with `{` (`Unexpected`) and a text of more than
  `MAX_FRAME` bytes (`Oversize`). So `frame_bounds` reads each frame that `encode_frame` builds.
- `encode_response` and `encode_event` give `EncodeError::Frame(Oversize)` for a value whose
  JSON text is longer than `MAX_FRAME`.

Proved with Kani (`frame.rs`, module `proofs`, built only with `cfg(kani)`). Ten of the eleven
harnesses call `frame_bounds`:

- `bounds_locates_payload`, `encode_then_bounds_roundtrips`, `split_ignores_trailing`,
  `strict_prefix_is_none`, `leading_nondigit_errs`, `oversize_is_rejected`: each checks one of the
  rules above on a small input.
- `zero_size_is_empty`, `too_many_digits_are_oversize`: the two rules for a size that cannot be
  one.
- `encode_smallest_then_bounds_roundtrips`: the encoder frames the text `{`, and the decoder
  finds it again.
- `encoder_accepts_exactly_an_object_start`: the rule of `encode_frame` for the first byte, on
  each text of 0 to 4 printable bytes. It calls the private `check_payload`.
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

- Encoding and decoding check only the first byte `{` of the payload. They do not check that
  the payload is JSON.
- `Response::with` accepts the keys `did`, `success` and `error`, which are also fields of the
  struct. Accepted: only the core calls it.
- No harness covers `decode_frame` or `message.rs`, and none covers the size rule of
  `encode_frame`. Unit tests do. The reasons are in
  [docs/verification.md](../../../docs/verification.md).

## Side Effects

- None. No I/O, no global state, no clock and no logging.
- The functions that return `Vec<u8>` or `String` allocate.
- `include_str!` in `lib.rs` reads two files from `docs/` when the compiler builds the crate.

## Verification

- Run: `cargo test -p hera-proto`
- Run the proofs: `cargo kani -p hera-proto` (see [docs/verification.md](../../../docs/verification.md))
