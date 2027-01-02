# SUPER / SPIRALS

The paradigm of the Hera project. SUPER describes the structure of the code. SPIRALS describes
how we work. Credit: Cyrus Radfar,
["Functional programming is the only way to scale with AI"](https://cyrusradfar.com/thoughts/functional-programming-is-the-only-way-to-scale-with-ai).

This file is the canonical home of the paradigm for the Hera project.

## SUPER: the structure of the code

- **S: Side effects at the edge.** I/O (the Matrix network, plugin sockets, the SQLite
  stores) lives only at the outermost layer. The decision logic in the middle is pure.

  In Hera this is literal: `decide(&mut RouterState, Input) -> Vec<Action>` performs no I/O.
  It returns intents (`Action`s) that the runtime at the edge executes.

- **U: Uncoupled logic (inject dependencies).** Logic never reaches out for its
  collaborators. The caller passes them in.

  Effects sit behind the traits `MatrixTransport`,
  `PluginSocket` and `PropertyStore`. Production has the real implementations, and tests have
  in-memory fakes. Nothing in the core constructs a network client or opens a file.

- **P: Pure and total functions.** Functions return a value for every input and have no
  hidden state. Code outside tests has no `unwrap`, `expect` or `panic!`, and the clippy lints
  of the workspace enforce that. An operation that can fail returns `Result` or `Option`.
  Totality makes the router fit for verification with Verus or Kani.

- **E: Explicit data flow.** Data moves in visible, linear steps: an `Input` arrives →
  `decide` produces `Action`s → the runtime executes them. No part acts on another part from a
  distance, and the parts share no mutable global. You can read the whole life of a request from top
  to bottom.

- **R: Replaceable by value.** The interface of a component defines it, and its identity does
  not. So each implementation that satisfies the trait can take the place of another.

  The SQLite `PropertyStore` and the in-memory fake can change places. So can the real
  `matrix-sdk` transport and `FakeMatrix`. This lets unit tests cover the core.

### Concrete house rules

1. `decide` is pure: no I/O, no clock, no randomness, no global state.
2. Effects go behind a trait, and the start of the program injects them.
3. No `unwrap`/`expect`/`panic!`/`todo!`/`unimplemented!` in code outside tests.
4. Tests use the in-memory fakes (`MemStore`, `FakeMatrix`, fake socket), never real I/O.
5. The pure parts carry machine-checked proofs. Kani covers the codec. Verus or Kani covers
   the invariants of the router: the namespace of property keys and the admin gate.

## SPIRALS: how we work

A loop and no line. Each task goes through these steps:

- **Sense:** read the issue, the plan task, the spec and the current code. Understand the
  real state before you change a thing.
- **Plan:** decide the smallest next step. Usually that is the next test that fails.
- **Inquire:** find the unknowns. Ask, prototype or read the reference. Do not guess.
- **Refine:** make the plan sharper with the results of Inquire.

Then act:

- **Act:** make the one change (red → green → commit, as TDD says).
- **Learn:** run the tests and the proofs, and take in what they say.
- **Scan:** step back. Did this break a neighbour? What is the next loop?

The spiral keeps each change small, verified and reversible. That lets an autonomous agent or
a person make progress and stay on course.
