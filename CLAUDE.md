# hera-core — project conventions

Hera is a Matrix-native, DaZeus-style bot: a small Rust **core daemon** plus a language-agnostic
**plugin protocol**. This repo is a single Cargo **workspace** (the `hera` workspace); member crates
live under `crates/`.

These conventions are **standing rules for every change** — they are not restated in each issue.
The implementation plan in [`docs/superpowers/plans/2026-06-26-hera-core.md`](docs/superpowers/plans/2026-06-26-hera-core.md)
is the task-by-task source of truth (full code + TDD steps); an issue that references a task `Tn`
means "implement that task, following these conventions."

## SUPER / SPIRALS

Read and follow [`docs/SUPER-SPIRALS.md`](docs/SUPER-SPIRALS.md). The non-negotiables:

- **The router `decide(&mut RouterState, Input) -> Vec<Action>` is PURE — no I/O.** It returns intent
  (`Action`s); the runtime at the edge executes them.
- **Effects live behind injected traits** (`MatrixTransport`, `PluginSocket`, `PropertyStore`), with
  real impls in production and in-memory fakes in tests. Logic never constructs its own collaborators.
- **Explicit, linear data flow:** `Input` → `decide` → `Action`s → runtime. No hidden global state.

## TDD — always

Every code change goes red → green → refactor:

1. Write the failing test first.
2. Run it; confirm it fails for the expected reason.
3. Write the minimal code to pass.
4. Run the test; confirm green.
5. Commit.

Commit frequently in small steps. Prefer many focused commits over one large one. Tests use the
in-memory fakes (`MemStore`, `FakeMatrix`, fake socket) — **never real network/disk/clock in tests.**

## Totality (enforced)

No `unwrap()` / `expect()` / `panic!()` / `todo!()` / `unimplemented!()` in non-test code — they are
`deny`-level clippy lints in the workspace `Cargo.toml`. Fallible operations return `Result` / `Option`.
`unsafe` is forbidden workspace-wide.

## Formal verification (Kani, with a test over the reachable states)

Verification is a first-class deliverable on the pure parts, alongside unit tests — do it whenever a
task touches these, even if the issue text is terse. [`docs/verification.md`](docs/verification.md)
lists each rule and how it is checked; keep it true.

- **`hera-proto` codec** → Kani harnesses: round-trip (`frame_bounds` finds back what `encode_frame`
  wrote) and panic-freedom over bounded inputs.
- **Router, socket and transport rules** → Kani cannot finish on `decide` itself (`String`,
  `BTreeMap`, `serde_json`). So put a safety rule in a small function on bytes, `bool`, integers or
  short text, and prove that function with Kani. Examples: property-key namespacing
  (`valid_plugin_id`, `namespaced_key`), admin gating (`command_verdict`), the token rule
  (`token_accepted`).
- **The use of those functions in `decide`** → the test
  `the_safety_rules_hold_in_every_reachable_state` runs `decide` in every state that its list of
  inputs can reach, and checks the safety rules after each step. Add a new kind of `Input` to its
  list, and a new safety rule about the connections to its checks. It is a test, not a proof: say
  so when you describe it.
- Place proofs in a module `proofs` behind `#[cfg(kani)]`, in the file of the function. Run
  `cargo kani -p hera-proto -p hera-core` if Kani is available; otherwise CI runs it. Raise the
  expected number of harnesses in `.github/workflows/verify.yml` when you add one.
- Check each new proof and each new rule of the state walk once with a wrong version of the code:
  it must fail.
- **The map of connections** → Verus, in the crate `hera-conn`. Change that map only through the
  functions of `hera-conn`. A new step on the map goes into that crate with a proof. Do not use
  `assume`, `admit` or `external_body` there.

## Definition of done (per task)

- New behavior is covered by a failing-then-passing test.
- `cargo test --all --all-features` passes.
- `cargo fmt --all -- --check` and `cargo clippy --all-targets --all-features -- -D warnings` are clean.
- Verification harnesses added/updated where the task touches the codec or router.
- `CHANGELOG.md` has an entry under Unreleased for each change that a plugin author or an operator
  can see, and `ROADMAP.md` is up to date. See the next section.
- A **code-review self-pass** has been run and its findings addressed.
- Work is committed on the current branch (the CI/PR/label flow is handled by the wrapper — do **not**
  open the PR or move labels yourself).

## Specs, plans and EGM reviews

EGM is the [Elephant-Goldfish Model](https://github.com/google/elephant-goldfish-model), a Claude
Code plugin. Reviewers that did not see the earlier conversation read a document and report what is
unclear, wrong or missing. Install it once, then start a new session:

```bash
claude plugin marketplace add google/elephant-goldfish-model
claude plugin install egm@egm
```

New work that the implementation plan does not cover, such as an item under Ideas in `ROADMAP.md`,
goes through this cycle:

1. **Spec:** write the design in `docs/designs/<subject>.md`, with the superpowers skill
   `brainstorming` or with `/egm:egm-draft`. [`property-store.md`](docs/designs/property-store.md)
   is an example.
2. **EGM review:** `/egm:egm-review` reviews the spec. Fix the findings, then have the changed text
   reviewed again. Stop when a round finds no new Blocker or Major finding. After 5 rounds, stop
   and give the open findings to the maintainer. The PR says what the review changed and what is
   still open.
3. **Plan:** the superpowers skill `writing-plans` turns the reviewed spec into a plan, in
   `docs/superpowers/plans/`, with the date and the subject in the file name. The design links
   to the plan and holds no list of files or steps of its own.
4. **Build:** follow the plan task by task, with TDD.

The rules:

- A task `Tn` already has a plan. Before you start it, check that plan against the current code and
  the pinned dependencies. If the plan is wrong or leaves a decision open, do steps 1 and 2 for the
  task, and add a note under its heading in the plan that links to the design. If not, build it.
- A bug fix or a dependency bump needs no spec, unless it changes a contract that
  [`docs/versioning.md`](docs/versioning.md) lists.
- An agent can start an EGM review without asking, but not after a small edit.
- Before a release, run `/egm:egm-drift-report docs/`. It compares the documents with the code. Fix
  what it finds, or give it to the maintainer.
- An EGM review does not replace the tests, the verification harnesses or the code review.
- If EGM is not available, as in a CI run, say in the PR that the review is still to be done. Do not
  tick its checkbox.

## Versions, changelog and roadmap

[`docs/versioning.md`](docs/versioning.md) has the rules. In short:

- The version in `[workspace.package]` of the root `Cargo.toml` is the only source of truth
  (semantic versioning). Do not raise it in a task: a release PR does that.
- Add each change that a plugin author or an operator can see to `CHANGELOG.md`, under Unreleased.
  A PR that changes `crates/` without an entry fails, unless it has the label `no-changelog`.
- Tick the task in [`ROADMAP.md`](ROADMAP.md) in the PR that finishes it.
- A PR title is a Conventional Commit.

## Do not touch (protected paths)

Never create or modify CI, secrets, or deploy config — these are human-owned and will be rejected:
`.github/**`, `*.sops.yaml`, `**/secrets/**`, `flux-system/**`, `clusters/**`. If a task seems to
require changing one of these, stop and leave a note in the work instead.

The rule is for work on a task or an issue. When the maintainer asks for a change to CI in so many
words, the change is allowed. Say in the PR that the maintainer asked for it.

## Stack notes

- **Rust 2021**, MSRV pinned in the workspace manifest; pin crate versions (Renovate bumps them).
- **SQLite** (`rusqlite`) for the property store; `matrix-sdk` (SQLite store, E2EE) for the transport.
- **Wire protocol:** DaZeus-style `[ascii-decimal-size]{json}` framing; `do`/`get` requests, subscribed
  `event`s, `command` registration, a namespaced KV `property` store.
- **`matrix-sdk` drifts** — verify its API against current docs.rs for the pinned version before writing
  transport code.
