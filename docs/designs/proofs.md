# Proofs of the router, the socket limits and the Matrix rules (T15)

* **Author:** Vetkat, drafted by Claude
* **Status:** In Review
* **Date:** 2027-01-01

--------------------------------------------------------------------------------

## Overview

Hera is a chat bot for Matrix. Its core is one process, and plugins are separate processes that
connect to it. The core has four parts with rules that matter for safety: the codec (`hera-proto`),
the router (`router.rs`), the plugin socket (`socket.rs`) and the Matrix transport (`matrix.rs`).

Today only the codec has machine-checked proofs: eleven Kani harnesses. Kani is a model checker
for Rust. A harness is a small function that gives the code inputs of any value, within a bound,
and states what must hold; Kani checks each possible input. The maintainer asked on 2027-01-01
that each relevant part has a formal proof, with Verus or Kani. This design says which rules get
a proof, how, and which do not, with the reason.

T15 in the plan asks for two proofs of the router (property namespacing and admin gating) and
leaves the tool open. This design decides the tool and widens the scope.

### Terms

* **Core function**: a small pure function on simple types (bytes, `bool`, integers) that holds
  one rule. "Core" is also the name of the daemon; in this document "core function" always has
  the word "function".
* **Wrapper**: the code that calls a core function with values from the router state or from a
  request.
* **Namespace**: the property keys of one plugin. They are the keys that start with the plugin
  id and a dot.

## The Problem

1. The rules of the router, the socket and the transport have unit tests and mutation checks,
   and no proof. A test checks the inputs that its author thought of.
2. The router cannot be given to Kani as it is. A trial on 2027-01-01 gave `decide_property` one
   plugin and a key of one character; the solver did not finish in 12 minutes. The router works
   on `String`, `BTreeMap` and `serde_json::Value`, and `docs/verification.md` already records
   that such code does not converge.

## Goals

* Each safety rule that can be a core function has a Kani proof.
* Each rule without a proof is listed, with the reason and with the test that covers it.
* The proofs run in CI on each pull request, as the codec proofs do.

## Non-Goals

* **A proof of `decide` as a whole.** See The Problem, point 2.
* **A proof of code that does I/O**: the socket tasks, `MatrixClient`, `SqliteStore`.
* **Verus.** See Alternative A.

## Open Questions

None.

## Critical User Journeys (CUJs)

### CUJ 1: A contributor changes a safety rule by mistake

* **Given**: a pull request that changes `command_verdict` so that a command with `admin_only`
  goes to a plugin when the sender is not an admin.
* **When**: the `kani` job runs.
* **Then**: the harness of proof P2 fails, and the pull request cannot merge.
* **Covered by**: P2, and the check of the proofs in the Verification Plan.

### CUJ 2: A contributor stops using a core function

* **Given**: a pull request that makes `dispatch_command` decide by itself, without
  `command_verdict`.
* **When**: the tests run.
* **Then**: a proof cannot see this. The unit tests of the router that exist for the rule fail
  if the new code is wrong.
* **Covered by**: the router tests `admin_only_command_denied_for_non_admin` and the others
  named in the table of proofs.

## Technical Plan (Architecture)

### The method: a proved core function and a tested wrapper

This is how the codec is built: `frame_bounds` is proved, and `decode_frame` is a thin wrapper
with unit tests. Each rule below moves into a core function. Kani proves the core function for
each input within the bound. Unit tests show that the wrapper uses it. So a proof says "the rule
is right for each input", and a test says "the router applies the rule". Both are needed, and
`docs/verification.md` says which is which.

A trial on 2027-01-01 ran four such proofs (P1 in a weaker form, P2, P7, P8) in the Kani image
of CI, with `hera-core` built with `matrix-sdk`: all four passed, the longest in 82 seconds. So
Kani builds the crate with the SDK, and no feature switch is needed.

### The proofs

| Id | Rule | Core function | What the harness checks | Bound |
| --- | --- | --- | --- | --- |
| P1 | The namespaces of two plugins are apart. | `namespaced_key(plugin_id, key) -> String`, `valid_plugin_id(&[u8]) -> bool` | For valid ids `p` and `q` that differ, and any `k` and `x`: `namespaced_key(q, k)` does not start with `namespaced_key(p, x)`. And `namespaced_key(p, k)` is `p`, a dot, `k`. | ids of 1 to 3 printable ASCII bytes, `k` and `x` of 0 to 2 |
| P2 | A command with `admin_only` never goes to a plugin when the sender is not an admin. | `command_verdict(in_rooms, admin_only, sender_is_admin) -> CommandVerdict` | With `admin_only` and no admin the verdict is never `Dispatch`. Outside the rooms of the command it is `Skip`, so no `permission denied` is sent there. | all 8 inputs |
| P3 | Nothing is handled for a connection that is unknown or not authenticated, but a `hello`. | `request_gate(known, authed, is_hello) -> Gate` | Unknown gives `Ignore`. Known and not authenticated gives `Hello` for a `hello` and `Close` for the rest. Only an authenticated connection gives `Handle`. | all 8 inputs |
| P4 | A `hello` is accepted only with the right token and a free, valid plugin id. | `hello_accepted(token_is_set, token_matches, id_is_valid, id_in_use) -> bool` | True exactly for `(true, true, true, false)`. | all 16 inputs |
| P5 | The size rule of the first frame does not depend on how the peer splits the bytes. | `first_frame_too_large(complete_payload: Option<usize>, buffered: usize) -> bool` | A complete frame is refused exactly when its payload is over `MAX_FIRST_FRAME`. For a frame with a payload up to `MAX_FIRST_FRAME` and up to 7 digits, no strict prefix of it is refused. | all `usize` values |
| P6 | The age rule is the distance to the clock, on both sides. | `is_current(now_ms, event_ms)` (exists) | True exactly when the two differ at most 120 000. The same result with the arguments swapped. No overflow. | all `u64` pairs |
| P7 | The inputs for the link take turns. | `link_input(was_up, sync_ok)` (exists) | Over 4 syncs with any results, from a link that is up: no two `Connected` and no two `Disconnected` follow each other, and the first is `Disconnected`. | all 16 runs |

P1 is the reason for the rule that a plugin id has no dot. The harness proves more than
"the key starts with the plugin id": it proves that a `get`, `set`, `delete` (where `x` is `k`)
and a `keys` with any prefix `x` of plugin `p` cannot reach a key of plugin `q`.

`namespaced_key` builds the key with `push_str`, not with `format!`: the formatting code of the
standard library is what the solver could not finish. `decide_property` and `decide_hello` call
the two functions. `decide_hello` checks `valid_plugin_id` on the bytes of the id.

### What gets no proof

| Rule | Reason | Covered by |
| --- | --- | --- |
| The wrappers: `decide` and its helpers call the core functions with the right values. | Needs `String`, `BTreeMap` and `serde_json` in the solver. | The router tests, with the mutation checks of each design. |
| A connection that the router asks to close is not in the state. | A rule about `BTreeMap` and a list of actions. | `a_connection_is_forgotten_when_the_router_closes_it` and three more tests. |
| At most one connection has a plugin id. | The search for the id in the state is on a `BTreeMap`; only its result goes into P4. | `a_second_connection_with_the_same_plugin_id_is_refused`. |
| The list of rooms is an allow-list. | Membership in a `BTreeSet<String>`. | The four tests of the room list. |
| The token is compared byte for byte. | `String` equality of the standard library. | `hello_with_bad_token_closes`. |
| The cut of `did` to 64 characters. | `String` and `chars`. | `a_response_that_is_too_large_becomes_a_short_failure_response`. |
| The connection limit and the time limit of the socket. | Tasks, a semaphore and a clock. | The socket tests on a paused clock. |
| `MatrixClient`, `SqliteStore`. | I/O. | The manual test of T16; the store tests. |
| `message_input`, `reaction_input`, `redaction_input`, `outgoing`. | Types of the SDK with `String` and JSON. | The tests of `matrix.rs`, with eleven mutation checks. |

The invariants "closed means forgotten" and "one connection for each plugin id" are the two
that the plan lists for T15 after the protocol hardening. They stay tested and not proved. This
is the main limit of this design.

### CI

The job `kani` of `.github/workflows/verify.yml` runs `cargo kani -p hera-proto`. It changes to
`cargo kani -p hera-proto -p hera-core`, and its report names both crates. The maintainer allowed
changes to CI for this repository, and the plan of T15 asks for this one; the pull request says
so. The run gets longer by the build of `hera-core` for Kani, about 2 minutes, and the proofs,
about 2 minutes.

## Alternatives Considered

### Alternative A: Verus

* **Pros**: Verus can state a rule over the whole of `decide`, with a model of the state.
* **Cons**: Verus needs its own pinned Rust toolchain, older than the Rust 1.101 of this
  workspace. It has no specifications for `serde_json`, and few for `BTreeMap` and `String`; each
  missing one is an assumption that nothing checks. The router would be written twice: the code
  and its model.
* **Reason for Rejection**: The unchecked assumptions would be larger than the wrappers that
  this design leaves to tests. The plan allows Kani for this case.

### Alternative B: Rewrite the router on simple types, so that Kani can take all of `decide`

* **Pros**: A proof of the whole function.
* **Cons**: A router state without `String` and maps, with fixed arrays, and a translation
  layer at its edge. The translation layer is then the unproved wrapper, and larger.
* **Reason for Rejection**: It moves the unproved part and makes the code worse to read.

### Alternative C: Keep tests only

* **Pros**: No work.
* **Cons**: Not what the maintainer asked for, and CLAUDE.md names the two router invariants as
  a deliverable.
* **Reason for Rejection**: The core functions are cheap, and P1 and P5 prove things that the
  tests only sample.

## Risks & Mitigations

* **A proof of a core function can be read as a proof of the router.** *Mitigation*:
  `docs/verification.md` has the two tables of this design, and each README states "proved" only
  for a core function.
* **P2 to P4 check few inputs.** A proof over 8 or 16 inputs is what a full test table also
  gives. *Mitigation*: they are cheap, they run in the same job, and they keep the rule in one
  place with a name. The document says plainly how small they are.
* **The run time of the `kani` job grows.** *Mitigation*: measured in the pull request; the job
  has no time limit problem at about 6 minutes.
* **P1 is bounded to short ids and keys.** The rule does not depend on the length: the argument
  is about the place of the first dot. *Mitigation*: the bound is stated; a unit test adds long
  ids and keys with dots in the key.

## Additional Resources

* [docs/verification.md](../verification.md): the proofs that exist and how to run them.
* [Protocol hardening](protocol-hardening.md) and [Matrix transport](matrix-transport.md): the
  rules that P3 to P7 are about.
* [CLAUDE.md](../../CLAUDE.md): "Formal verification (Verus + Kani)".

## Future Improvements

* A proof of "closed means forgotten" and "one connection for each plugin id", if a model
  checker for Rust handles `BTreeMap` well.

--------------------------------------------------------------------------------

## Detailed Implementation Plan

The refactors come first, each with the tests that exist staying green; then the harnesses. A
harness cannot be "red first" in the TDD sense for code that is right, so each gets a check:
break the core function, run Kani, see the harness fail, undo.

### Target Files to Create/Modify

#### 1. `crates/hera-core/src/router.rs` (Modify)

* **Scope**: `decide_request`, `decide_hello`, `decide_property`, `dispatch_command`; new
  `namespaced_key`, `valid_plugin_id`, `command_verdict`, `request_gate`, `hello_accepted`, the
  enums `CommandVerdict` and `Gate`; a module `proofs` behind `#[cfg(kani)]` with P1 to P4.
* **Proposed Changes**: the four functions call the core functions. No behavior changes: each
  router test passes unchanged. New unit tests: the tables of the core functions, and long ids
  and keys for `namespaced_key`.

#### 2. `crates/hera-core/src/socket.rs` (Modify)

* **Scope**: `FrameReader::next_request`; new `first_frame_too_large`; a module `proofs` with P5.
* **Proposed Changes**: both size checks of the first frame become one call. No behavior
  changes.

#### 3. `crates/hera-core/src/matrix.rs` (Modify)

* **Scope**: a module `proofs` with P6 and P7.
* **Proposed Changes**: harnesses only.

#### 4. `.github/workflows/verify.yml` (Modify)

* **Scope**: the step "Run Kani proofs and report".
* **Proposed Changes**: see CI.

#### 5. `docs/verification.md`, the READMEs, `CHANGELOG.md`, `ROADMAP.md`, the plan

* **Scope**: "What is proven today"; Invariants and Verification of
  `crates/hera-core/src/README.md`; the line of T15; the note under Task 15.
* **Proposed Changes**: the two tables; the choice of Kani over Verus with the reason; how to
  run the proofs of `hera-core`; tick T15. `CHANGELOG.md` gets no entry: a plugin author or an
  operator sees no change, so the pull request has the label `no-changelog`.

### Verification Plan

* **Compilation/Build**: `cargo build --all --all-features`
* **Unit Tests**: `cargo test --all --all-features`
* **Proofs**: `cargo kani -p hera-proto -p hera-core`, in the Kani image of CI, before the push
  and in the job `kani`.
* **Check of the proofs**: one change for each of P1 to P7, each undone before the next; the
  harness must fail.
  * P1: accept a plugin id with a dot in `valid_plugin_id`.
  * P2: give `Dispatch` for `admin_only` without an admin.
  * P3: give `Handle` for a connection that is not authenticated.
  * P4: accept when the id is in use.
  * P5: refuse by the buffer at `MAX_FIRST_FRAME` and not at `MAX_FIRST_FRAME` + 7.
  * P6: make `is_current` accept each time stamp after `now_ms`.
  * P7: give `Connected` for each sync that worked.
* **Static Analysis & Linting**: `cargo fmt --all -- --check`,
  `cargo clippy --all-targets --all-features -- -D warnings`,
  `RUSTDOCFLAGS="-D rustdoc::broken_intra_doc_links" cargo doc --no-deps --all-features`,
  `npx --yes markdownlint-cli@0.50.1 '**/*.md' --ignore target`

--------------------------------------------------------------------------------

Drafted with EGM.
