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
and were first run by the `kani` job of its pull request. No harness covers the size rule of `encode_frame`: it needs a text of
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

### `hera-core` core functions — Kani

Kani did not finish in 12 minutes on parts of the router's `decide`: its state and inputs are
`String`, `BTreeMap` and `serde_json::Value`. [The design](designs/proofs.md) has the
measurements. So each safety rule that Kani can check is in a small function of its own, on
bytes, `bool`, integers or short text, and Kani proves that function. The proofs are behind
`#[cfg(kani)]` in the file of their function.

| Harness | File | Property |
| --- | --- | --- |
| `a_token_is_accepted_only_when_it_is_set_and_equal` | `router.rs` | `token_accepted` is true exactly when the configured token is not empty and the given token has the same bytes. Tokens of 0 to 4 bytes of any value. |
| `a_valid_plugin_id_is_not_empty_and_has_no_dot` | `router.rs` | `valid_plugin_id` is true exactly for an id that is not empty and has no dot. Ids of 0 to 4 bytes of any value. |
| `namespaces_of_two_plugins_are_apart` | `router.rs` | No key is in the namespaces of two valid plugin ids that differ. Valid ids of 1 to 4 bytes, keys of 0 to 8 bytes, of any value. |
| `a_namespaced_key_is_in_the_namespace_of_its_plugin` | `router.rs` | `namespaced_key` gives the id, a dot and the key. Ids and keys of 0 to 2 printable ASCII bytes. |
| `a_command_for_admins_is_never_sent_to_a_plugin_for_a_non_admin` | `router.rs` | `command_verdict` never gives `Dispatch` for an `admin_only` command and a sender who is not an admin, and gives `Skip` outside the rooms of the command. All 8 inputs. |
| `no_part_of_an_accepted_first_frame_is_refused` | `socket.rs` | The size rule of the first frame: a complete frame is refused exactly over 4096 bytes of payload, and no shorter part of an accepted frame is refused. 1 to 7 size digits, a payload up to `MAX_FRAME` (1 MiB). |
| `the_age_rule_is_the_distance_to_the_clock_on_both_sides` | `matrix.rs` | `is_current` is true exactly when the event is at most 120 seconds (120 000 ms) before or after the clock. All pairs of `u64`; no overflow. |
| `a_link_input_comes_exactly_for_a_change_and_names_the_new_state` | `matrix.rs` | `link_input` gives an input exactly for a change of the link, and it names the new state. All 4 inputs. |

The longest takes about 63 seconds; the others take at most 3 seconds (Kani 0.69.0,
2027-01-01). For each harness, a change that breaks its rule made the harness fail.

What the namespace proofs do not show: a plugin names its own id in `hello`, and all plugins
share one token. The namespaces of two ids are apart; a process is not held to one id.

### `hera-core`: rules checked by tests, not proofs

A proof of a small function does not show that the router uses it. Tests do.

**The state walk** is the test `the_safety_rules_hold_in_every_reachable_state` in `router.rs`.
It runs the real `decide` with each input of a fixed list in each state that those inputs can
reach from one start state (296 states, 67 inputs). It is exhaustive for its list of inputs and
its one start state. It is a test, not a proof: it says nothing about other inputs. After each
step it checks these rules:

1. A connection that the router asks to close is not in the state.
2. A connection is authenticated exactly when it has a valid plugin id, and at most one
   connection has a given id.
3. A frame goes only to a connection that is authenticated.
4. The key of each property action is in the namespace of the plugin of its connection.
5. A request before `hello` gives no action for another connection and changes no other
   connection.
6. Only a `hello` with the right token authenticates a connection.
7. A command for admins reaches no plugin when the sender is not an admin.
8. The plugin id of an authenticated connection never changes.
9. No action names a room outside the list of rooms, and an event of such a room gives no
   action.
10. `decide` changes only the connections.

**Rules with unit tests only:**

| Rule | Test |
| --- | --- |
| With no token in the configuration, no `hello` is accepted (`token_accepted` has a proof). | `with_no_token_in_the_configuration_no_hello_is_accepted` |
| A command with rooms is sent only in its rooms (`command_verdict` has a proof; the search in the rooms has none). | `a_command_with_rooms_is_sent_only_in_its_rooms_and_gives_no_refusal_outside` |
| Each request for a room is refused outside the list of rooms. The state walk has two of the requests. | `requests_for_a_room_outside_the_list_are_refused` |
| An empty command prefix turns commands off. | `an_empty_command_prefix_turns_commands_off` |
| The store matches keys and prefixes byte for byte. | `sqlite_answers_as_mem_store_on_random_operations`, which compares `SqliteStore` with `MemStore` |
| The bot ignores its own events and events that are not current (`is_current` has a proof). | `inbound_3_message_of_the_bot_gives_nothing`, `inbound_8_an_event_that_is_not_current_gives_nothing` |
| The size rule of the first frame holds for each split, and only for the first frame. | `reader_takes_a_first_frame_of_the_largest_size_however_it_is_split`, `reader_refuses_a_first_frame_that_is_too_large_however_it_is_split`, `reader_has_no_small_limit_after_the_first_request` |
| At most 64 connections; 10 seconds for the first request. | `accept_loop_drops_a_connection_over_the_limit`, `connection_without_a_first_request_ends_after_the_time_limit` |
| A connection whose queue is full is closed. | `connection_ends_at_once_when_its_queue_is_full` |
| The `Debug` text of `MatrixConfig` shows no secret. | `config_1_debug_shows_no_secret` |

**Rules with no automated check:**

| Rule | Checked by |
| --- | --- |
| `MatrixClient::run_sync` keeps the result of the last sync as the state of the link. The link proof is about one step and relies on this. | The manual test of T16. |
| The rest of `MatrixClient`: login, sync, sending. | The manual test of T16. |
| The socket does not log frame bytes. | Code review. |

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
  Kani harnesses over `decide`. Kani did not finish on parts of `decide`, so Kani proves the
  core functions and the state walk checks `decide`. See [the design](designs/proofs.md).
- **Verus for the rules about the connections** — next. A trial on 2027-01-01 (Verus
  0.2026.12.27, Rust 1.100.1) proved "a connection that the router asks to close is forgotten"
  on a `BTreeMap`, for any number of connections, in under one second. Open: the proof of "at
  most one connection has a given plugin id", the build inside the crate, and a CI job. It
  gets a design of its own.
- **Faster CI** — ✅ done: `verify` runs proofs inside a prebuilt image
  (`ghcr.io/vetkat/hera-core/kani-ci`) on every PR. See the CI note above.
