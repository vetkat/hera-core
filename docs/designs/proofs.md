# Proofs of the router, the socket limits and the Matrix rules (T15)

* **Author:** Vetkat, drafted by Claude
* **Status:** In Review
* **Date:** 2027-01-01

--------------------------------------------------------------------------------

## Overview

Hera is a chat bot for Matrix. Its core is one process, and plugins are separate processes that
connect to it. The core has four parts with rules that matter for safety: the codec (`hera-proto`),
the router (`router.rs`), the plugin socket (`socket.rs`) and the Matrix transport (`matrix.rs`).

Before this design only the codec had machine-checked proofs: eleven Kani harnesses. Kani is a
model checker for Rust. A harness is a small function that gives the code inputs of any value,
within a bound, and states what must hold; Kani checks each possible input. The maintainer asked
on 2027-01-01 that each relevant part has a formal proof, with Verus or Kani.

Task 15 of [the plan](../superpowers/plans/2026-06-26-hera-core.md) asks for two proofs of the
router, property namespacing and admin gating, with Verus or, if that is not practical, with Kani
harnesses over `decide`. `decide` is the one pure function of the router: it takes the state and
an input, and returns the actions for the runtime. This design does three things that the plan
does not say:

1. It uses Kani and not Verus.
2. It does not run Kani on `decide`. Kani cannot finish on it, and this was measured. Kani
   proves small functions that hold the rules, and a test walks every state that `decide` can
   reach to check the rules on `decide` itself.
3. It adds proofs for one rule of the socket and two rules of the Matrix transport.

### Terms

* **Core function**: a small pure function on simple types (bytes, `bool`, integers) that holds
  one rule. "Core" is also the name of the daemon; in this document "core function" always has
  the word "function".
* **Wrapper**: the code that calls a core function with values from the router state or from a
  request.
* **Namespace** of a plugin id `p`: each key that is `p`, then a dot, then any text, also no
  text. The router never builds the key with no text for `get`, `set` and `delete`: it refuses
  an empty key.
* **State walk**: the test `the_safety_rules_hold_in_every_reachable_state`. See below.
* **Mutation check**: the code is made wrong on purpose in one place, and a named proof or
  test must then fail. It shows that the proof or the test is not empty.

## The Problem

1. The rules of the router, the socket and the transport have unit tests. A unit test checks
   the inputs that its author thought of.
2. Kani cannot check `decide`. Its state and its inputs are `String`, `BTreeMap` and
   `serde_json::Value`, and the solver does not finish on them. Three measurements, all with
   Kani 0.69.0 on 2027-01-01:

   | Harness | Result |
   | --- | --- |
   | One call of `decide_property` with a key of 1 byte | No result in 12 minutes. |
   | Remove two ids from a `BTreeMap<u64, Connection>` with two entries | No result in 12 minutes. |
   | Search a plugin id in a `BTreeMap` with three entries | No result in 12 minutes. |

3. So "a Kani harness over `decide`", as `CLAUDE.md` and the plan ask, cannot be had.

## Goals

1. Each safety rule that fits in a function on simple types has a Kani proof.
2. Each safety rule of the router is also checked on `decide` itself, for each state that it
   can reach with a small set of inputs.
3. `docs/verification.md` says for each rule how it is checked: a proof, the state walk or
   a unit test.

## Non-Goals

* A proof of `decide` as a whole, of the socket tasks or of `MatrixClient`.
* A proof of `SqliteStore`. It is I/O. Its tests compare it with `MemStore` on random operations.
* A change in behavior. The refactor moves code; each existing test passes without a change.

## Open Questions

1. **For the maintainer:** you asked for a formal proof of all relevant parts. This design
   gives a Kani proof of each rule as a small function, and a test over every reachable state
   for the use of the rules in `decide`. The second is exhaustive for its inputs, but it is
   a test and not a proof. Is that what you asked for? The other path is Alternative B, which
   rewrites the router.
2. **For the maintainer:** `CLAUDE.md` says "Kani harnesses over the pure `decide`". That line
   needs other words after this design. An agent does not change `CLAUDE.md` on its own.

## Critical User Journeys (CUJs)

### CUJ 1: A contributor changes a safety rule by mistake

1. A contributor edits `command_verdict` and the admin check gets lost.
2. The `kani` job fails on `a_command_for_admins_is_never_sent_to_a_plugin_for_a_non_admin`.
3. The state walk and `admin_only_command_denied_for_nonadmin` fail in the `ci` job too.

### CUJ 2: A contributor stops using a core function

1. A contributor writes the admin check again, inline in `dispatch_command`, and gets it wrong.
2. No Kani proof fails: the core function is right and is not used.
3. The state walk fails, because it checks `decide` and not the function.

## Technical Plan (Architecture)

### The method: three layers

| Layer | What it checks | Where it runs |
| --- | --- | --- |
| Kani proof of a core function | The rule, for each input within the bound. | The `kani` job. |
| State walk | The rules on the real `decide`, in each state that a set of inputs can reach. | `cargo test`. |
| Unit test | One case of a wrapper, by name. | `cargo test`. |

This is the method of the codec one level up: there Kani proves `frame_bounds` on bytes, and
tests cover `decode_frame`, which adds the `String`.

### The proofs

All are in a module `proofs` behind `#[cfg(kani)]` in the file of their function.

| Harness | Function | What it proves | Bound | Time |
| --- | --- | --- | --- | --- |
| `a_valid_plugin_id_is_not_empty_and_has_no_dot` | `valid_plugin_id(&[u8])` | It is true exactly when the id is not empty and has no byte `.`. | ids of 0 to 4 bytes of any value | 1 s |
| `namespaces_of_two_plugins_are_apart` | `valid_plugin_id`, `in_namespace` | No key is in the namespaces of two valid ids that differ. | ids of 0 to 4 bytes, keys of 0 to 8 bytes, of any value | 3 s |
| `a_namespaced_key_is_in_the_namespace_of_its_plugin` | `namespaced_key(&str, &str)` | The result is the id, a dot and the key, so it is in the namespace of the id. | ids and keys of 0 to 2 printable ASCII bytes | 63 s |
| `a_command_for_admins_is_never_sent_to_a_plugin_for_a_non_admin` | `command_verdict(in_rooms, admin_only, sender_is_admin)` | With `admin_only` and no admin the verdict is never `Dispatch`. Outside the rooms it is `Skip`, so nothing is sent there, also no refusal. In all other cases it is `Dispatch`. | all 8 inputs | under 1 s |
| `no_part_of_an_accepted_first_frame_is_refused` | `first_frame_too_large(complete, buffered)` | A complete first frame is refused exactly when its payload is over `MAX_FIRST_FRAME` (4096). If a frame is accepted, no shorter part of it is refused. | 1 to 7 size digits, a payload up to `MAX_FRAME`, each shorter part | under 1 s |
| `the_age_rule_is_the_distance_to_the_clock_on_both_sides` | `is_current(now_ms, event_ms)` | It is true exactly when the two times differ at most 120 000 ms (`MAX_AGE`), before or after. The harness states this with two subtractions, not with `abs_diff`. No overflow. | all pairs of `u64` | under 1 s |
| `a_link_input_comes_exactly_for_a_change_and_names_the_new_state` | `link_input(was_up, sync_ok)` | An input comes exactly when the result of a sync differs from the state of the link, and it names the new state. | all 4 inputs | under 1 s |

Notes on what the proofs say and do not say:

* **Namespacing** is three facts. The first two harnesses prove that the namespaces of two
  plugins have no key in common, for keys as bytes. The third proves that the router's
  function builds a key in the namespace of the plugin. The state walk checks that each
  `Property` action of `decide` has such a key. A fourth fact is not proved: the store matches
  keys and prefixes byte for byte. The store tests cover it.
* The bound of 4 and 8 bytes is not a limit of the rule. The argument is the same for each
  length: two ids that differ and have no dot cannot both be followed by a dot at the start of
  one key. The solver checks it for the small lengths.
* `command_verdict` is a table of 8 rows. A test over 8 inputs would check the same. It has a
  Kani proof because `CLAUDE.md` names admin gating as a rule for verification.
* The link proof is one step. That `Connected` and `Disconnected` take turns over many syncs
  follows from it, if the caller keeps the result of the last sync as the new state. The
  caller does that with one `swap` in `MatrixClient::run`, which has no test (see below).
* The first-frame proof is about the two thresholds. That the reader calls the function with
  the right numbers is covered by
  `reader_takes_a_first_frame_of_the_largest_size_however_it_is_split` and
  `reader_refuses_a_first_frame_that_is_too_large_however_it_is_split`. In the reader the
  function gets `Some(payload size)` for a complete frame, and `None` with the length of the
  buffer, after line ends at its front are dropped, for a frame that is not complete. The rule
  holds only until the reader gave its first request
  (`reader_has_no_small_limit_after_the_first_request`).

Each proof failed after a change that breaks its rule: nine mutation checks, at least one for
each harness.

### The state walk

`the_safety_rules_hold_in_every_reachable_state` starts from a state with a token, one admin
and one room. It applies each input of a fixed list to each state that it finds, until no new
state comes. `decide` is pure, so two states with the same connections behave the same, and
the walk ends. It finds 296 states and checks about 17 000 steps.

The inputs: for three connections, connect, disconnect, `hello` with a right and a wrong token
and the plugin ids `a`, `b`, `a.b` and the empty id, and eight requests; two room messages with
a command, from an admin and from another user; the event that the link is up.

After each step it checks:

1. A connection that the router asks to close is not in the state.
2. A connection is authenticated exactly when it has a plugin id; the id is valid; no two
   connections have the same id.
3. A frame goes only to a connection that is authenticated.
4. The key of each `Property` action is in the namespace of the plugin of its connection.
5. A request of a connection that is not authenticated has no effect outside that connection.
6. Only a `hello` with the right token authenticates a connection.
7. A command for admins reaches no plugin when the sender is not an admin.

Its limits: it is a test. It covers each list of inputs of any length, but only from this set
of inputs. The step from three connections and two ids to any number is an argument, not
a check: the rules depend on whether ids are equal, not on what they are. A new kind of
`Input` is not in the walk until someone adds it to the list.

Eight mutation checks of the router made it fail. One did not at first (a wrong token was
accepted), which is why rule 6 is in the list.

### What has no proof

A rule is in this table when it limits what a plugin or a user of a room can do or read, and
no Kani proof covers it.

| Rule | Why no proof | Checked by |
| --- | --- | --- |
| `decide` uses the core functions with the right values. | `String`, `BTreeMap` and `serde_json` in the solver: measured, see The Problem. | The state walk, rules 2, 4 and 7. |
| A connection that the router asks to close is forgotten. | `BTreeMap`: measured. | The state walk, rule 1; `a_connection_is_forgotten_when_the_router_closes_it`. |
| At most one connection has a given plugin id. | `BTreeMap`: measured. | The state walk, rule 2; `a_second_connection_with_the_same_plugin_id_is_refused`. |
| Nothing is handled before `hello`; the token must match. | The token is a `String`. | The state walk, rules 5 and 6; `first_frame_must_be_hello`, `hello_with_bad_token_closes`. |
| Events go only to authenticated connections. | `BTreeMap`. | The state walk, rule 3; `link_events_go_only_to_authenticated_connections`. |
| A command with rooms is sent only in its rooms. | `BTreeSet<String>`. | `a_command_with_rooms_is_sent_only_in_its_rooms_and_gives_no_refusal_outside`. |
| The list of rooms is an allow-list. | `BTreeSet<String>`. | `events_of_a_room_outside_the_list_give_no_action`, `requests_for_a_room_outside_the_list_are_refused`. |
| An empty command prefix turns commands off. | `String`. | `an_empty_command_prefix_turns_commands_off`. |
| The store matches keys and prefixes byte for byte. | I/O. | `sqlite_answers_as_mem_store_on_random_operations`. |
| The bot ignores its own events and events that are not current. | Types of the SDK. `is_current` has a proof. | `inbound_3_message_of_the_bot_gives_nothing`, `inbound_8_an_event_that_is_not_current_gives_nothing`. |
| The limits of the socket: 64 connections, 10 seconds for the first request, the queue, the memory for one connection. | Tasks, a semaphore and a clock. | The socket tests on a paused clock. |
| The socket does not log frame bytes; `MatrixConfig` shows no secret in its `Debug` text. | A rule about text for people. | Code review; `config_1_debug_shows_no_secret`. |
| `MatrixClient`, with the `swap` of the link state. | I/O against a homeserver. | No automated test. The manual test of T16. |

## Alternatives Considered

### Alternative A: Verus

Verus proves a rule for each length, where Kani proves it up to a bound. For this design that
matters for one proof, the namespaces, and the argument there is short (see the notes above).

* **Cons:** a second proof tool with its own pinned toolchain, a second CI job and a second
  image, for one lemma. Verus on `decide` itself would need specifications for `serde_json`
  and `BTreeMap`, which do not exist.
* **Decision:** rejected for now. It stays possible for the core functions: they are on bytes
  and `bool`, which Verus handles.

### Alternative B: Rewrite the router on simple types, so that Kani can take all of `decide`

* **Pros:** proofs of the whole function.
* **Cons:** a router on fixed arrays and byte slices, with a copy at each edge. It is harder to
  read and to change, for all later work.
* **Decision:** rejected. The state walk checks the real `decide` at a small cost.

### Alternative C: A Kani proof of the search for a plugin id, on a slice

A core function on `&[(u64, Option<&[u8]>)]` can be proved: if the ids are apart and the
function says that an id is free, they stay apart. The wrapper copies the map into the slice.

* **Cons:** a copy for each `hello`, and the proof is about the slice, not about the map.
* **Decision:** rejected. The state walk checks the rule on the map itself.

### Alternative D: Random lists of inputs

A test that gives `decide` long random lists of inputs and checks the same rules.

* **Decision:** not now. The state walk covers each list over its inputs. Random text adds
  long and odd ids and keys; the namespace proof covers those for the key rule.

### Alternative E: Tests only

* **Decision:** rejected. The maintainer asked for proofs, and the core functions cost little.

## Risks & Mitigations

* **Risk:** a reader takes "proved" for more than it is. *Mitigation:* `docs/verification.md`
  has one table for the proofs and one for the rules without a proof, and says of the state
  walk that it is a test.
* **Risk:** the `kani` job gets slow, because Kani builds `hera-core` with `matrix-sdk`.
  *Mitigation:* measured on this machine: the build and the proofs of both crates take
  about 6 minutes in one run (2027-01-01), of which about 3 minutes are the eleven proofs of the codec. If that grows, the transport can go behind a feature.
* **Risk:** a Kani update makes a proof slow. *Mitigation:* the version is pinned; an update
  is a pull request of its own, and its `kani` job shows the times.
* **Risk:** the list of inputs of the state walk gets old. *Mitigation:* the test checks the
  number of states, 296. A change of the state or the inputs changes that number, and the
  author must look.

## Additional Resources

* [`docs/verification.md`](../verification.md): what is proved, and how to run it.
* [`protocol-hardening.md`](protocol-hardening.md): the source of most rules of the router and
  the socket.
* [`matrix-transport.md`](matrix-transport.md): the source of the age rule and the link rule.

## Future Improvements

* A ping of the protocol would add inputs and a time rule to the router; the state walk needs
  them then.
* Verus for the namespace rule, if a proof for each length is wanted.

## Detailed Implementation Plan

### Target Files to Create/Modify

1. `crates/hera-core/src/router.rs`: the functions `forget_closed`, `plugin_id_in_use`,
   `valid_plugin_id`, `namespaced_key`, `in_namespace` (only for proofs and tests) and
   `command_verdict` with the type `CommandVerdict`; `decide`, `decide_hello`,
   `decide_property` and `dispatch_command` call them. `namespaced_key` uses `push_str` and
   not `format!`, so that Kani can check it. The module `proofs`. The state walk and two unit
   tests.
2. `crates/hera-core/src/input.rs`: `Input` and `MatrixInput` get `Clone`, for the walk.
3. `crates/hera-core/src/socket.rs`: `first_frame_too_large`, used at the two places in
   `FrameReader::next_request`; the module `proofs`.
4. `crates/hera-core/src/matrix.rs`: the module `proofs`.
5. `.github/workflows/verify.yml`: `cargo kani -p hera-proto -p hera-core`, and a report
   title that names no crate. The maintainer allowed CI changes, and the plan asks for this.
6. `docs/verification.md`, the READMEs, `ROADMAP.md` and a note in the plan. No entry in
   `CHANGELOG.md`: nothing changes for a plugin author or an operator.

### Verification Plan

* Each existing test passes with no change to it.
* `cargo kani -p hera-proto -p hera-core` verifies 18 harnesses: 11 and 7.
* One mutation check or more for each new harness, for each rule of the state walk, and for
  each place where `decide` calls a core function.
