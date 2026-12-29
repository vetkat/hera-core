# SUPER / SPIRALS

The paradigm Hera is built under. **SUPER** describes how the code is *structured*;
**SPIRALS** describes how we *work*. Credit: Cyrus Radfar,
["Functional programming is the only way to scale with AI"](https://cyrusradfar.com/thoughts/functional-programming-is-the-only-way-to-scale-with-ai).

This file is the canonical home of the paradigm for the Hera project.

## SUPER — how the code is structured

- **S — Side-effects at the edge.** I/O (the Matrix network, plugin sockets, the SQLite
  stores) lives only at the outermost layer. The decision logic in the middle is pure.
  In Hera this is literal: `decide(&RouterState, Input) -> Vec<Action>` performs **no I/O** —
  it returns *intents* (`Action`s) that the runtime at the edge executes.

- **U — Uncoupled logic (inject dependencies).** Logic never reaches out for its
  collaborators; they are passed in. Effects sit behind traits — `MatrixTransport`,
  `PluginSocket`, `PropertyStore` — with real implementations in production and in-memory
  fakes in tests. Nothing in the core constructs a network client or opens a file.

- **P — Pure & total functions.** Functions return a value for every input and have no
  hidden state. No `unwrap`/`expect`/`panic!` in non-test code (enforced by workspace
  clippy lints); fallible operations return `Result`/`Option`. Totality is what makes the
  router amenable to Verus/Kani verification.

- **E — Explicit data flow.** Data moves in visible, linear steps: an `Input` arrives →
  `decide` produces `Action`s → the runtime executes them. No spooky action at a distance,
  no shared mutable globals. You can read a request's whole lifecycle top-to-bottom.

- **R — Replaceable by value.** Components are defined by their interface, not their
  identity, so any implementation that satisfies the trait is interchangeable — the SQLite
  `PropertyStore` and the in-memory fake are swapped freely; the real `matrix-sdk` transport
  and `FakeMatrix` are swapped freely. This is what makes the core unit-testable.

### Concrete house rules

1. `decide` is pure: no I/O, no clock, no randomness, no global state.
2. Effects go behind a trait and are injected at startup.
3. No `unwrap`/`expect`/`panic!`/`todo!`/`unimplemented!` in non-test code.
4. Tests use the in-memory fakes (`MemStore`, `FakeMatrix`, fake socket), never real I/O.
5. The pure parts carry machine-checked proofs (Kani on the codec; Verus/Kani on the
   router invariants — property-key namespacing and admin gating).

## SPIRALS — how we work

A loop, not a line. Each task spirals through:

- **Sense** — read the issue, the plan task, the spec, and the current code. Understand the
  real state before touching anything.
- **Plan** — decide the smallest next step (usually: the next failing test).
- **Inquire** — surface unknowns; ask, prototype, or read the reference rather than guess.
- **Refine** — sharpen the plan with what Inquire turned up.

→ then act:

- **Act** — make the one change (red → green → commit, per TDD).
- **Learn** — run the tests/proofs; absorb what they say.
- **Scan** — step back: did this break a neighbour? what's the next loop?

The spiral keeps each change small, verified, and reversible — which is exactly what lets
an autonomous agent (or a human) make progress without drifting.
