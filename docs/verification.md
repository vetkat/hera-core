# Formal verification

Hera verifies the **pure** parts of the core with model checking, alongside the TDD unit tests.
This doc records what is proven, how to run it, and the conventions that keep proofs tractable.

## What is proven today

### `hera-proto` framing codec — Kani

The codec is split so the verifiable logic is allocation-free:

- **`frame_bounds(buf) -> Result<Option<(start, end)>, FrameError>`** — the framing arithmetic. It
  locates the payload of the first complete frame as *indices* into `buf`, doing no allocation and no
  payload UTF-8 validation. **This is the verified core.**
- **`decode_frame`** — a thin wrapper that runs `frame_bounds`, then `from_utf8` + `to_owned` to
  materialize the payload as a `String`. Covered by unit tests, not Kani (see "Why" below).

Kani proofs (in `crates/hera-proto/src/frame.rs`, behind `#[cfg(kani)]`), each verified in under 80 seconds by the `kani` job (2027-01-01):

| Harness | Property |
| --- | --- |
| `bounds_locates_payload` | A valid frame with arbitrary content is located at the right indices. |
| `encode_then_bounds_roundtrips` | `encode_frame` and `frame_bounds` are inverses (content + length preserved). |
| `split_ignores_trailing` | A complete frame followed by arbitrary trailing bytes decodes to exactly that frame — multi-frame buffers split unambiguously. |
| `strict_prefix_is_none` | Every strict prefix of a valid frame yields `Ok(None)` — no early/spurious frame, no premature error. |
| `leading_nondigit_errs` | A leading non-digit (non-newline) byte is rejected as `Unexpected`. |
| `oversize_is_rejected` | A declared size > `MAX_FRAME` is rejected as `Oversize` (no huge allocation). |
| `zero_size_is_empty` | A declared size of 0, written with 1 to 7 zeros, is rejected as `Empty`. |
| `too_many_digits_are_oversize` | More than 7 digits are rejected as `Oversize`, whatever they are and whatever follows, also with no `{`. |
| `encode_smallest_then_bounds_roundtrips` | The smallest text that the encoder accepts, `{`, is located back exactly. |
| `encoder_accepts_exactly_an_object_start` | `encode_frame` accepts a text of 0 to 4 printable bytes exactly when it is not empty and starts with `{`. |
| `bounds_never_panics` | `frame_bounds` never panics on any 8-byte input. |

The four rows before the last were added with the [protocol hardening](designs/protocol-hardening.md)
and were first run by the `kani` job of its pull request; Kani is not installed on the machine
where they were written. No harness covers the size rule of `encode_frame`: it needs a text of
more than 1 MiB, which is far outside what the model checker can hold. A unit test checks it.
No harness covers `message.rs`, which is `serde_json` on text.

### Why `decode_frame` itself isn't a Kani harness

Proving round-trip through `decode_frame` is **intractable** for CBMC: `String`/`Vec`/`to_string`/
`parse`/`from_utf8` over symbolic input does not converge (the original round-trip proof ran > 11
minutes, then timed out). Verifying the allocation-free `frame_bounds` instead is both fast and the
property that matters; the `String` wrapper adds only a UTF-8 check and a copy of an already-located
slice, which is trivially correct and exercised by the unit tests. This is also better design — the
allocation lives at the edge (SUPER).

### Why the bounds are small

The framing logic is **uniform in payload length** — the same digit-scan / `{` check / copy-`size`-
bytes path runs regardless of content or size. Small symbolic inputs therefore exercise every branch;
multi-digit size parsing is covered by `oversize_is_rejected` (7 digits). Larger unwinds add cost
without adding coverage.

## How to run it

```sh
# One-time: install Kani (needs a current Rust to build the installer; Kani then uses its own toolchain).
cargo install --locked kani-verifier
cargo-kani setup            # downloads CBMC + Kani's toolchain (~1 GB, several minutes)

# Run all proofs in the crate:
cargo kani -p hera-proto
# Or a single harness:
cargo kani -p hera-proto --harness encode_then_bounds_roundtrips
```

> If the repo's `rust-toolchain.toml` (pinned to an older Rust) makes `cargo install kani-verifier` fail with
> an `edition2024` error, install Kani from outside the repo or move the pin aside — Kani runs its own
> toolchain regardless.

CI runs this automatically via [`.github/workflows/verify.yml`](../.github/workflows/verify.yml)
on **every** push and PR. Proofs run inside a prebuilt Kani image
(`ghcr.io/vetkat/hera-core/kani-ci:<version>`, built from
[`Dockerfile.kani`](../Dockerfile.kani)), so there is no per-run Kani install and the check stays
fast on every run — no narrow trigger needed. The workflow's `ensure-image` job rebuilds and
publishes the image only when the pinned version changes.

**Bumping Kani:** the version is pinned by `KANI_VERSION` in `verify.yml` (and the matching
`hera-core/kani-ci:<version>` container tag). Edit both literals to the same version in one PR; that PR's
CI builds the new image and re-runs the proofs, so a bump only merges once the new Kani version
verifies green. `renovate.json` holds a rule that bumps both, for when Renovate runs on this repo.

## Roadmap

- **Router (`hera-core`, tasks T4–T8)** — once the pure `decide` exists, add invariants for
  **property-key namespacing** (a plugin can only touch `<plugin_id>.*` keys) and **admin gating**
  (no `admin_only` command dispatched to a non-admin). Per the spec these are **Verus** pre/post-
  conditions; if Verus on the router proves impractical, express them as Kani harnesses over the pure
  `decide` (which is a tractable target, like `frame_bounds`). Record the outcome here.
- **Faster CI** — ✅ done: `verify` runs proofs inside a prebuilt image
  (`ghcr.io/vetkat/hera-core/kani-ci`) on every PR. See the CI note above.
