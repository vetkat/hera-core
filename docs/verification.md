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

### `hera-core`: the core functions, with Kani

Kani cannot finish on the router's `decide`: its state and inputs are `String`, `BTreeMap` and
`serde_json::Value`. [The design](designs/proofs.md) has the measurements. So each safety rule
that fits in a small function on bytes, `bool` and integers is such a function, and Kani
proves that function. The proofs are behind `#[cfg(kani)]` in the file of their function.

| Harness | File | Property |
| --- | --- | --- |
| `a_valid_plugin_id_is_not_empty_and_has_no_dot` | `router.rs` | `valid_plugin_id` is true exactly for an id that is not empty and has no dot. Ids of 0 to 4 bytes. |
| `namespaces_of_two_plugins_are_apart` | `router.rs` | No key is in the key namespaces of two valid plugin ids that differ. Ids up to 4 bytes, keys up to 8 bytes, of any value. |
| `a_namespaced_key_is_in_the_namespace_of_its_plugin` | `router.rs` | `namespaced_key` gives the id, a dot and the key. Ids and keys of 0 to 2 printable ASCII bytes. |
| `a_command_for_admins_is_never_sent_to_a_plugin_for_a_non_admin` | `router.rs` | `command_verdict` never gives `Dispatch` for an `admin_only` command and a sender who is not an admin, and gives `Skip` outside the rooms of the command. All 8 inputs. |
| `no_part_of_an_accepted_first_frame_is_refused` | `socket.rs` | The size rule of the first frame: a complete frame is refused exactly over 4096 bytes of payload, and no shorter part of an accepted frame is refused. |
| `the_age_rule_is_the_distance_to_the_clock_on_both_sides` | `matrix.rs` | `is_current` is true exactly when the event is at most 120 seconds before or after the clock. All pairs of `u64`; no overflow. |
| `a_link_input_comes_exactly_for_a_change_and_names_the_new_state` | `matrix.rs` | `link_input` gives an input exactly for a change of the link, and it names the new state. All 4 inputs. |

The longest takes about 63 seconds; the others take at most a few seconds (2027-01-01). Each
failed once after a change that breaks its rule.

### `hera-core`: what is a test and not a proof

A proof of a small function does not show that the router uses it. Two kinds of tests do:

- **The state walk**, `the_safety_rules_hold_in_every_reachable_state` in `router.rs`. It runs
  the real `decide` with each input of a fixed list in each state that those inputs can reach
  (296 states), and checks seven rules after each step: closed means forgotten, one connection
  for each plugin id, frames only for authenticated connections, property keys in the namespace
  of the plugin, no effect of a request before `hello`, only the right token authenticates, and
  no command for admins for a sender who is not an admin. It is exhaustive for its inputs. It
  is a test, not a proof: it says nothing about inputs that are not in its list.
- **Unit tests** for one case each.

The design has [the table of rules without a proof](designs/proofs.md#what-has-no-proof), with
the test for each. `MatrixClient` has no automated test.

## How to run it

```sh
# One-time: install Kani (needs a current Rust to build the installer; Kani then uses its own toolchain).
cargo install --locked kani-verifier
cargo-kani setup            # downloads CBMC + Kani's toolchain (~1 GB, several minutes)

# Run all proofs, as CI does:
cargo kani -p hera-proto -p hera-core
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

- **Router (`hera-core`)** — ✅ done in T15, in another way than planned. The plan was Verus, or
  Kani harnesses over `decide`. `decide` turned out not to be a target that Kani can finish, so
  Kani proves the core functions and the state walk checks `decide`. Verus was not used: it is
  a second tool with its own toolchain and CI job, and it would add a proof for each length to
  one rule only. See [the design](designs/proofs.md).
- **Faster CI** — ✅ done: `verify` runs proofs inside a prebuilt image
  (`ghcr.io/vetkat/hera-core/kani-ci`) on every PR. See the CI note above.
