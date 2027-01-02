# Proofs of the router, the socket limits and the Matrix rules (T15)

* **Author:** Vetkat, drafted by Claude
* **Status:** Accepted. The work is built. No question is open.
* **Date:** 2027-01-01

--------------------------------------------------------------------------------

## Overview

Hera is a chat bot for Matrix. Its core is one process, and plugins are separate processes that
connect to it. Four parts have rules that matter for safety: the codec (`hera-proto`), the router
(`router.rs`), the plugin socket (`socket.rs`) and the Matrix transport (`matrix.rs`).

Before this design only the codec had machine-checked proofs: eleven Kani harnesses. Kani is a
model checker for Rust. A harness is a small function that gives the code inputs of any value,
within a bound, and states what must hold. Kani checks each possible input. The maintainer asked
on 2027-01-01 that each relevant part has a formal proof, with Verus or Kani.

Task 15 of [the plan](../superpowers/plans/2026-06-26-hera-core.md) asks for two proofs of the
router: the property namespace and the admin gate. It asks for Verus or, if that is not
practical, for Kani harnesses over `decide`. `decide` is the only public function of the
router. It does no I/O. It takes the state and an input, changes the state, and returns the
actions for the runtime. This
design does three things that the plan does not say:

1. It uses Kani. Verus comes after it, with a design of its own (see Alternative A).
2. It does not run Kani on `decide`. Kani gave no result in 12 minutes on three parts of it
   (see The Problem). Kani proves small functions that hold the rules, and a test walks every
   state that `decide` can reach from one start state with a fixed list of inputs.
3. It adds proofs for one rule of the socket and two rules of the Matrix transport.

### Terms

* **Core function**: a small function without I/O that holds one rule and that Kani can
  check: on bytes, `bool`, integers or short text. "Core" is also the name of the daemon. In
  this document "core function" always has the word "function".
* **Wrapper**: the code that calls a core function with values from the router state or from a
  request.
* **Namespace** of a plugin id `p`: each key that is `p`, then a dot, then any text, which can
  be empty. The router never builds the key with no text for `get`, `set` and `delete`: it refuses
  an empty key.
* **State walk**: the test `the_safety_rules_hold_in_every_reachable_state`, which the section
  "The state walk" describes.
* **Mutation check**: the author makes the code wrong on purpose in one place, and a named
  proof or test must then fail. It shows that the proof or the test is not empty.

## The Problem

1. The rules of the router, the socket and the transport have unit tests. A unit test checks
   the inputs that its author thought of.
2. Kani did not finish on parts of `decide`. Its state and its inputs are `String`, `BTreeMap`
   and `serde_json::Value`. Three measurements, all with Kani 0.69.0 and its default settings
   on 2027-01-01. The harnesses were trials and are not in the repository. Not tried: stubs
   for the map, another solver, function contracts.

   | Harness | Result |
   | --- | --- |
   | One call of `decide_property` with a key of 1 byte | No result in 12 minutes. |
   | Remove two ids from a `BTreeMap<u64, Connection>` with two entries | No result in 12 minutes. |
   | Search a plugin id in a `BTreeMap` with three entries | No result in 12 minutes. |

3. So this design has no Kani harness over `decide`, which the plan asks for.

## Goals

1. Each safety rule that fits in a function on simple types has a Kani proof.
2. A test also checks the safety rules of the router about the connections on `decide` itself.
   It does so for each state that `decide` can reach from one start state with a fixed list
   of inputs.
3. `docs/verification.md` names the check of each rule: a proof, the state walk, a unit test,
   or nothing automated.

## Non-Goals

* A proof of `decide` as a whole, of the socket tasks or of `MatrixClient`.
* A proof of `SqliteStore`. It is I/O. Its tests compare it with `MemStore` on random operations.
* A change in behavior. The refactor moves code, and each existing test passes without a
  change.

## Open Questions

1. **For the maintainer:** you asked for a formal proof of all relevant parts. This design
   gives a Kani proof of each rule as a small function, and a test over every reachable state
   for the use of the rules in `decide`. The second is exhaustive for its inputs, but it is
   a test and not a proof. This design reads "relevant parts" as the four parts in the
   Overview. Is that enough until Verus covers the rules about the connections
   (Alternative A)?

On 2027-01-01 the maintainer asked to reword the proof section of `CLAUDE.md`, and asked
if Verus can work on the router. The trial under Alternative A answers the second. The
question above was still open then.

On 2027-01-02 the maintainer answered the question: "yes, and Alternative A is done." Verus now
proves the rules about the map of connections, in the crate `hera-conn`. See
[verus-connections.md](verus-connections.md).

## Critical User Journeys (CUJs)

### CUJ 1: A contributor changes a safety rule by mistake

1. A contributor edits `command_verdict` and the admin check gets lost.
2. The `kani` job fails on `a_command_for_admins_is_never_sent_to_a_plugin_for_a_non_admin`.
3. The state walk and `admin_only_command_denied_for_nonadmin` fail too, in the `rust` job of
   the `ci` workflow.

### CUJ 2: A contributor stops using a core function

1. A contributor writes the admin check again, inline in `dispatch_command`, and gets it wrong.
2. No Kani proof fails: the core function is right and is not used.
3. The state walk or a unit test fails, because they check `decide` and not the function. The
   state walk has one command, for admins and with no rooms. A mistake that shows only for a
   command with rooms fails
   `a_command_with_rooms_is_sent_only_in_its_rooms_and_gives_no_refusal_outside`.

## Technical Plan (Architecture)

### The method: three layers

| Layer | What it checks | Where it runs |
| --- | --- | --- |
| Kani proof of a core function | The rule, for each input within the bound. | The `kani` job. |
| State walk | The rules on the real `decide`, in each state that a set of inputs can reach. | `cargo test`. |
| Unit test | One case of a wrapper, by name. | `cargo test`. |

The codec uses the same method: Kani proves `frame_bounds` on bytes, and tests cover
`decode_frame`, which adds the `String`.

### The proofs

All are in a module `proofs` behind `#[cfg(kani)]` in the file of their function.

| Harness | Function | What it proves | Bound | Time |
| --- | --- | --- | --- | --- |
| `a_valid_plugin_id_is_not_empty_and_has_no_dot` | `valid_plugin_id(&[u8])` | It is true exactly when the id is not empty and has no byte `.`. | ids of 0 to 4 bytes of any value | 1 s |
| `a_token_is_accepted_only_when_it_is_set_and_equal` | `token_accepted(configured, given)` | A token is accepted exactly when the configured token is not empty and the given token has the same bytes. | tokens of 0 to 4 bytes of any value | under 1 s |
| `namespaces_of_two_plugins_are_apart` | `valid_plugin_id`, `in_namespace` | No key is in the namespaces of two valid ids that differ. | valid ids of 1 to 4 bytes, keys of 0 to 8 bytes, of any value | 3 s |
| `a_namespaced_key_is_in_the_namespace_of_its_plugin` | `namespaced_key(&str, &str)` | The result is the id, a dot and the key, so it is in the namespace of the id. | ids and keys of 0 to 2 printable ASCII bytes | 63 s |
| `a_command_for_admins_is_never_sent_to_a_plugin_for_a_non_admin` | `command_verdict(in_rooms, admin_only, sender_is_admin)` | With `admin_only` and a sender who is not an admin the verdict is never `Dispatch`. Outside the rooms it is `Skip`: nothing is sent there, and no refusal either. In all other cases it is `Dispatch`. | all 8 inputs | under 1 s |
| `no_part_of_an_accepted_first_frame_is_refused` | `first_frame_too_large(complete, buffered)` | A complete first frame is refused exactly when its payload is over `MAX_FIRST_FRAME` (4096). If a frame is accepted, no shorter part of it is refused. | 1 to 7 size digits, a payload up to `MAX_FRAME`, each shorter part | under 1 s |
| `the_age_rule_is_the_distance_to_the_clock_on_both_sides` | `is_current(now_ms, event_ms)` | It is true exactly when the two times differ at most 120 000 ms (`MAX_AGE`), before or after. The harness states this with two subtractions, not with `abs_diff`. No overflow. | all pairs of `u64` | under 1 s |
| `a_link_input_comes_exactly_for_a_change_and_names_the_new_state` | `link_input(was_up, sync_ok)` | An input comes exactly when the result of a sync differs from the state of the link, and it names the new state. | all 4 inputs | under 1 s |

Notes on what the proofs say and do not say:

* **The namespace rule** rests on four facts. Kani proves two: the namespaces of two valid ids
  have no key in common, and `namespaced_key` builds a key in the namespace of its id. The
  state walk checks the third: each `Property` action of `decide` has such a key. The store
  tests cover the fourth: the store matches keys and prefixes byte for byte.
* Four proofs have a bound on length: the token, the plugin id, the namespaces and
  `namespaced_key`. No proof covers longer text or, for `namespaced_key`, bytes outside ASCII.

  The argument for the namespaces is the same for each length. Take two ids that differ and
  have no dot. One key cannot start with both ids and a dot after each.

  `namespaced_key` is three appends, which do not depend on the bytes. `token_accepted` and `valid_plugin_id` are one comparison and one
  search of the standard library on bytes, with no path that depends on the length. These are
  arguments, not checks. A real token and most plugin ids are longer than 4 bytes.
* `command_verdict` is a table of 8 rows and `link_input` one of 4. A test over those inputs
  would check the same. `command_verdict` has a Kani proof because `CLAUDE.md` names the admin
  gate as a rule for verification.
* The link proof is one step. That `Connected` and `Disconnected` take turns over many syncs
  follows from it, if the caller keeps the result of the last sync as the new state. The
  caller does that with one `swap` in `MatrixClient::run_sync`, which has no automated test.
* The first-frame proof is about the two thresholds. Two tests cover that the reader calls the
  function with the right numbers:
  `reader_takes_a_first_frame_of_the_largest_size_however_it_is_split` and
  `reader_refuses_a_first_frame_that_is_too_large_however_it_is_split`.

  For a complete frame the reader passes `Some(payload size)`. For a frame that is not complete it passes `None`
  and the length of the buffer. Before that it drops line ends at the front of the buffer.
  The rule applies only until the reader gives its first request
  (`reader_has_no_small_limit_after_the_first_request`).

The author ran ten mutation checks on the proved functions, at least one for each harness. Each
made its harness fail.

### The state walk

`the_safety_rules_hold_in_every_reachable_state` has one start state: one token, one admin,
one room and the command prefix `!`. It applies each input of a fixed list to each state that
it finds, until no new state comes. `decide` changes only the connections of the state (the
test checks that), so two states with the same connections behave the same. There are 296
such states, so the state walk ends. It checks 19 832 steps (296 states, 67 inputs).

The inputs:

* For three connections: connect, disconnect, and `hello` with a right and a wrong token and
  the plugin ids `a`, `b`, `a.b` and the empty id.
* For three connections: ten requests, two of them for a room outside the list.
* Three room messages with a command.
* Two reactions.
* The two events of the link.

Not in the list: a redaction, `unsubscribe`, the other requests for a room, and `property`
with `delete`.

After each step it checks:

1. A connection that the router asks to close is not in the state.
2. A connection is authenticated exactly when it has a plugin id. The id is valid. No two
   connections have the same id.
3. A frame goes only to a connection that is authenticated.
4. The key of each `Property` action is in the namespace of the plugin of its connection.
5. A request of a connection that is not authenticated gives no action for another
   connection and does not change another connection.
6. Only a `hello` with the right token authenticates a connection.
7. A command for admins reaches no plugin when the sender is not an admin.
8. The plugin id of an authenticated connection does not change. One input is outside this
   rule: `PluginConnected` with the number of a connection that exists puts a new connection,
   not authenticated, in its place. The socket gives each connection a new number, so the
   runtime does not send that input.
9. No action names a room outside the list of rooms, and an event of such a room gives no
   action.
10. `decide` changes only the connections.

Its limits: it is a test. It covers each list of inputs of any length, but only from its one
start state and its list of inputs. The step from three connections and two valid ids to any
number is an argument and no check. The rules depend on the fact that two ids are equal or
differ, and not on the ids themselves. A new kind of `Input` is not in the state walk until someone adds it to the list.

The author ran eleven mutation checks on the router. Ten made the state walk fail. One did
not (the router accepted a wrong token), so the author added rule 6. Then it failed too.

The author ran eight more mutation checks on the router, where it calls a proved function or a
helper. Each made a test fail. [The plan](../superpowers/plans/2027-01-01-proofs.md) lists
them. The places in
`socket.rs` and `matrix.rs` that call a proved function had no mutation check here.

### What has no proof

[`docs/verification.md`](../verification.md#hera-core-rules-checked-by-tests-not-proofs) has
the list of the rules without a proof, in three groups: checked by the state walk, checked by
unit tests only, and with no automated check. The reasons are the measurements in The Problem
(`BTreeMap`, `String` with formatting), and for the socket and the transport: tasks, a clock
and I/O.

What the namespace proofs do not give: a plugin names its own id in `hello`, and all plugins
share one token. So the proofs show that the namespaces of two ids are apart. They do not show
that a process keeps to one id. [`property-store.md`](property-store.md) has this under Trust.

## Alternatives Considered

### Alternative A: Verus

Verus proves a rule for each length and each number of connections, where Kani proves it up to
a bound and the state walk checks three connections. An earlier text of this design rejected
Verus for reasons that were out of date. A trial on 2027-01-01 with Verus 0.2026.12.27, which
pins Rust 1.100.1, gave this:

* Verus has specifications for `BTreeMap`, `Vec` and `String` of the standard library.
* It proved "the state forgets a connection that the router asks to close, and no other
  connection changes" on a `BTreeMap<u64, Conn>`, for any number of connections and actions, in under
  one second. It rejected the same code without the `remove`.
* It accepted the code of "at most one connection has a given plugin id", with a loop over the
  map and a comparison of `String`. The proof of that rule was not finished in the trial.
* Not tried: the code inside the crate, built by `cargo` together with `matrix-sdk`. Also not
  tried: a CI job.
  `serde_json::Value` has no specifications, so the part of `decide` that reads a request
  stays outside a proof.

* **Decision:** not in this design. Verus for the rules about the connections has a design of
  its own, [`verus-connections.md`](verus-connections.md), which finished the open proof. The
  Kani proofs and the state walk stay.

### Alternative B: Rewrite the router on simple types, so that Kani can take all of `decide`

* **Pros:** proofs of the whole function.
* **Cons:** a router on fixed arrays and byte slices, with a copy at each edge. Each later
  change of the router must keep to those types.
* **Decision:** rejected. The state walk checks the real `decide` in `cargo test`.

### Alternative C: A Kani proof of the search for a plugin id, on a slice

Kani can prove a core function on `&[(u64, Option<&[u8]>)]`: if the ids are apart and the
function says that an id is free, they stay apart. The wrapper copies the map into the slice.

* **Cons:** a copy for each `hello`, and the proof is about the slice, not about the map.
* **Decision:** rejected. The state walk checks the rule on the map itself.

### Alternative D: Random lists of inputs

A test that gives `decide` long random lists of inputs and checks the same rules.

* **Decision:** not now. The state walk covers each list over its inputs. Random text would
  add long ids and keys and bytes outside ASCII, which no proof covers.

### Alternative E: Tests only

* **Decision:** rejected. The maintainer asked for proofs, and the eight proofs take under
  two minutes together.

## Risks & Mitigations

* **Risk:** a reader takes "proved" for more than it is. *Mitigation:* `docs/verification.md`
  has one table for the proofs and lists for the rules without a proof, and says of the state
  walk that it is a test.
* **Risk:** `MatrixClient::run_sync` keeps the link state with one `swap`, and nothing
  automated checks it. The link proof is about one step only. *Mitigation:* the manual test of
  T16 restarts the homeserver and looks for one `DISCONNECT` and one `CONNECT`.
* **Risk:** someone removes a proof by mistake, or Kani does not end. *Mitigation:* the `kani` job
  fails when it verifies fewer than 19 harnesses, and it has a time limit of 30 minutes.
* **Risk:** the `kani` job gets slow, because Kani builds `hera-core` with `matrix-sdk`.
  *Mitigation:* measured in the CI image on the machine of the author: the build and the
  proofs of both crates take about 6 minutes in one run (2027-01-01). If the job takes more
  than 15 minutes, the transport can go behind a feature.
* **Risk:** a Kani update makes a proof slow. *Mitigation:* the workflow pins the version. An
  update is a pull request of its own, and its `kani` job shows the times.
* **Risk:** the list of inputs of the state walk gets old. *Mitigation:* the test checks the
  number of states, 296. A change that adds or removes reachable states changes that number,
  and the author must look. A new kind of `Input` that nobody adds to the list does not change
  it. Only review finds that.

## Additional Resources

* [`docs/verification.md`](../verification.md): the list of the proofs, and how to run them.
* [`protocol-hardening.md`](protocol-hardening.md): the source of most rules of the router and
  the socket.
* [`matrix-transport.md`](matrix-transport.md): the source of the age rule and the link rule.

## Future Improvements

* A ping of the protocol would add inputs and a time rule to the router. The state walk needs
  them then.
* Verus for the rules about the connections, and then for the four proofs with a bound on
  length. See Alternative A.

--------------------------------------------------------------------------------

## Detailed Implementation Plan

The plan is in [`2027-01-01-proofs.md`](../superpowers/plans/2027-01-01-proofs.md).
