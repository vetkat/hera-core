# Formal verification

Hera checks the parts of the core that do no I/O with a model checker, next to the unit tests.
This document lists the proofs, the rules that only tests check, and how to run the proofs.
[`formal-methods-explained.md`](formal-methods-explained.md) explains the tools.

## The proofs of today

### `hera-proto` framing codec: Kani

The codec has two layers, so that the logic with a proof allocates nothing:

- `frame_bounds(buf) -> Result<Option<(start, end)>, FrameError>` holds the arithmetic of the
  framing. It finds the payload of the first complete frame as indices into `buf`. It allocates
  nothing and does not check the payload for UTF-8. Kani proves this function.
- `decode_frame` is a thin wrapper. It calls `frame_bounds`, then `from_utf8` and `to_owned`, to
  give the payload as a `String`. Unit tests cover it. Kani does not: see the reason below.

The proofs are in `crates/hera-proto/src/frame.rs`, behind `#[cfg(kani)]`. The `kani` job
verified each one in under 80 seconds (2027-01-01).

| Harness | Property |
| --- | --- |
| `bounds_locates_payload` | A valid frame with any content is found at the right indices. |
| `encode_then_bounds_roundtrips` | `encode_frame` and `frame_bounds` are inverses: the content and the length come back. |
| `split_ignores_trailing` | A complete frame with any bytes after it gives exactly that frame. So a buffer with more than one frame splits in one way only. |
| `strict_prefix_is_none` | Each shorter part of a valid frame gives `Ok(None)`: no early frame and no early error. |
| `leading_nondigit_errs` | A first byte that is not a digit and not a line end is refused as `Unexpected`. |
| `oversize_is_rejected` | A size over `MAX_FRAME` is refused as `Oversize`, so there is no huge allocation. |
| `zero_size_is_empty` | A size of 0, written with 1 to 7 zeros, is refused as `Empty`. |
| `too_many_digits_are_oversize` | More than 7 digits are refused as `Oversize`, whatever they are and whatever follows, also with no `{`. |
| `encode_smallest_then_bounds_roundtrips` | The smallest text that the encoder accepts, `{`, is found back exactly. |
| `encoder_accepts_exactly_an_object_start` | `encode_frame` accepts a text of 0 to 4 printable bytes exactly when it is not empty and starts with `{`. |
| `bounds_never_panics` | `frame_bounds` does not panic on any input of 8 bytes. |

The four rows before the last came with the [protocol hardening](designs/protocol-hardening.md).
No harness covers the size rule of `encode_frame`: it needs a text of more than 1 MiB, which the
model checker cannot hold. A unit test checks it. No harness covers `message.rs`, which is
`serde_json` on text.

### Why `decode_frame` has no Kani harness

CBMC cannot finish a round-trip proof through `decode_frame`. `String`, `Vec`, `to_string`,
`parse` and `from_utf8` over symbolic input do not converge: the first round-trip proof ran for
more than 11 minutes and timed out. The proof of `frame_bounds` is fast, and it is about the
property that matters. The wrapper adds only a UTF-8 check and a copy of a slice that
`frame_bounds` found, and the unit tests cover those. The allocation is at the edge, as SUPER
asks.

### Why the bounds are small

The framing logic does not depend on the length of the payload. The same path runs for each
content and each size: scan the digits, check the `{`, take `size` bytes. So small symbolic
inputs reach each branch. `oversize_is_rejected` covers a size of 7 digits. A larger unwind
bound costs time and covers nothing more.

### `hera-core` core functions: Kani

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

The longest takes about 63 seconds, and the others take at most 3 seconds (Kani 0.69.0,
2027-01-01). For each harness, a change that breaks its rule made the harness fail.

What the namespace proofs do not show: a plugin names its own id in `hello`, and all plugins
share one token. The namespaces of two ids are apart. Nothing holds a process to one id.

### `hera-rs` wait before a new connection: Kani

The plugin SDK waits before it connects again, so that a plugin does not connect to the core
without a pause. `retry_delay` gives the wait for a count of failures.

| Harness | File | Property |
| --- | --- | --- |
| `the_wait_is_bounded_and_never_gets_shorter` | `backoff.rs` | `retry_delay` does not panic. The wait is at most 60 seconds. After a failure it is at least 1 second. One failure more never gives a shorter wait. Every `u32`. |

The harness takes about 1 second (Kani 0.69.0, 2027-01-02). Four wrong versions of the function
each made it fail:

- no limit on the doublings
- no limit of 60 seconds
- no wait after one failure
- a shorter wait after a failure more

Tests check the other rules of the SDK, and they are no proofs. The client refuses each request
after a call that failed on the connection or that the plugin cancelled. Events that arrive
before a response keep their order. `Connector::reconnect` closes the old connection before it
opens a new one. The tests in `crates/hera-core/src/sdk_tests.rs` run the SDK against the real
socket server and the real runtime loop.

### `hera-conn` connection steps: Verus

The router changes its map of connections only through four functions of the crate `hera-conn`.
Verus proves each one for any number of connections and for plugin ids of any length.
[The design](designs/verus-connections.md) has the reasons.

| Function | What Verus proves |
| --- | --- |
| `connect` | The map has the new connection, with no plugin id and not authenticated. No other connection changes. |
| `disconnect` | The map does not have the connection. No other connection changes. |
| `claim` | The result is true exactly when the connection exists, has no plugin id, and no other connection has the id that it asks for. On true it is authenticated with that id and keeps its subscriptions and commands. On false nothing changes. No other connection changes. |
| `forget` | Each id that it gets is gone. Each other connection stays and does not change. |

Each function also keeps this property: no two connections have the same plugin id.

Verus reports "15 verified, 0 errors" in about 40 seconds (Verus 0.2026.12.27, 2027-01-02).
Twelve changes that break a rule each made Verus report an error.

What Verus does not prove:

- The router is outside the proof. The state walk and review check that `decide` calls these
  functions with the right connection, and changes the map in no other way.
- Verus takes the specifications of `BTreeMap` and `String` in `vstd`, the library of Verus,
  as true.
- Verus reads the standard library of Rust 1.100.1. The build of the daemon uses Rust 1.101.

### `hera-core`: rules checked by tests, not proofs

A proof of a small function does not show that the router uses it. Tests do.

**The state walk** is the test `the_safety_rules_hold_in_every_reachable_state` in `router.rs`.
It runs the real `decide` with each input of a fixed list in each state that those inputs can
reach from one start state (296 states, 67 inputs). It is exhaustive for its list of inputs and
its one start state. It is a test, not a proof: it says nothing about other inputs. After each
step it checks these rules:

1. A connection that the router asks to close is not in the state.
2. A connection has the flag `authed` exactly when it has a valid plugin id, and at most one
   connection has a given id.
3. A frame goes only to a connection with the flag `authed`.
4. The key of each property action is in the namespace of the plugin of its connection.
5. A request before `hello` gives no action for another connection and changes no other
   connection.
6. Only a `hello` with the right token authenticates a connection.
7. A command for admins reaches no plugin when the sender is not an admin.
8. The plugin id of an authenticated connection does not change. `PluginConnected` with the
   number of a connection that exists is outside this rule: it puts a new connection, not
   authenticated, in its place.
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
| The runtime does not wait for Matrix, keeps the order of sends, and answers `busy` when its queue is full. | `a_send_that_waits_does_not_stop_the_loop`, `sends_keep_their_order`, `a_full_queue_answers_busy_to_a_send_and_to_members` |
| A `keys` response has no key of another plugin. | `a_keys_response_has_no_plugin_prefix_and_no_key_of_another_plugin` |
| The log never shows the plugin token, also when a plugin gives its parameters in the wrong order. | `the_plugin_id_of_a_hello_is_shown_only_when_it_is_safe`, `the_debug_text_and_the_errors_show_no_secret` |
| The plugin token has 32 to 1024 printable ASCII characters. | `the_token_rule` |
| At most 64 connections; 10 seconds for the first request. | `accept_loop_drops_a_connection_over_the_limit`, `connection_without_a_first_request_ends_after_the_time_limit` |
| A connection whose queue is full is closed, and so is one whose write takes more than 10 seconds. | `connection_ends_at_once_when_its_queue_is_full`, `connection_ends_when_a_write_takes_too_long` |
| The socket gives each connection a new number, and sends one connect, then the requests, then one disconnect. Rule 8 of the state walk relies on this. | `connection_numbers_are_separate`, `connection_gives_connect_request_disconnect` |
| The `Debug` text of `MatrixConfig` shows no secret. | `config_1_debug_shows_no_secret` |

**Rules with no automated check:**

| Rule | Checked by |
| --- | --- |
| `MatrixClient::run_sync` keeps the result of the last sync as the state of the link. The link proof is about one step and relies on this. | The manual test of T16. |
| The rest of `MatrixClient`: login, sync, sending, and the warning for an event that it cannot decrypt, which also uses `is_current`. | The manual test of T16. |
| The socket does not log frame bytes. | Code review. |

## How to run it

```sh
# One time: install Kani. The installer needs a current Rust. Kani then uses its own toolchain.
cargo install --locked kani-verifier
cargo-kani setup            # downloads CBMC + Kani's toolchain (~1 GB, several minutes)

# Run all proofs, as CI does:
cargo kani -p hera-proto -p hera-core -p hera-rs
# Or a single harness:
cargo kani -p hera-proto --harness encode_then_bounds_roundtrips
```

For the Verus proofs, get the release that `verify.yml` names (`VERUS_VERSION`) from
<https://github.com/verus-lang/verus/releases>, unpack it, and put its folder on your `PATH`.
Install the Rust toolchain that the release needs, with the components `rustc-dev` and
`llvm-tools`. Then:

```sh
cargo verus verify -p hera-conn
```

CI runs the proofs in [`.github/workflows/verify.yml`](../.github/workflows/verify.yml), on each
push and each pull request. The job fails when fewer harnesses verify than it expects, and it has
a time limit of 30 minutes. The job `verus` in the same file runs the Verus proofs. The
branches require both jobs: a pull request cannot merge while one fails.

The proofs run in an image with Kani in it, `ghcr.io/vetkat/hera-core/kani-ci:<version>`, built
from [`Dockerfile.kani`](../Dockerfile.kani). So a run does not install Kani. The `ensure-image`
job of the workflow builds and publishes the image only when the pinned version changes.

To move to a new Kani version, make two changes in one pull request. Change `KANI_VERSION` in
`verify.yml`, and change the tag of the container `hera-core/kani-ci:<version>` to the same
version. The CI of that pull request builds the new image and runs the proofs again. So the
change merges only when the new version verifies all of them. `renovate.json` has a rule that changes both, for when Renovate
runs on this repository.

## Roadmap

- **Router (`hera-core`)**: done in T15, in another way than planned. The plan was Verus, or
  Kani harnesses over `decide`. Kani did not finish on parts of `decide`, so Kani proves the
  core functions and the state walk checks `decide`. See [the design](designs/proofs.md).
- **Verus for the rules about the connections**: done, in the crate `hera-conn`. See
  [the design](designs/verus-connections.md). Next: a type that lets the router change the map
  only through the proved functions, and the four Kani proofs with a bound on length.
- **Faster CI**: done. The `kani` job runs the proofs in an image that holds Kani.
