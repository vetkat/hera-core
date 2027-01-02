# hera-core: project conventions

Hera is a bot for Matrix in the style of DaZeus. It has a small core daemon in Rust and a plugin
protocol that any language can use. This repo is one Cargo workspace (the `hera` workspace). Its
member crates are in `crates/`.

These conventions hold for every change. An issue does not repeat them. The
implementation plan in
[`docs/superpowers/plans/2026-06-26-hera-core.md`](docs/superpowers/plans/2026-06-26-hera-core.md)
is the source of truth for each task, with the full code and the TDD steps. An issue that names a
task `Tn` means: build that task, and follow these conventions.

## SUPER / SPIRALS

Read and follow [`docs/SUPER-SPIRALS.md`](docs/SUPER-SPIRALS.md). These rules have no exception:

- The router `decide(&mut RouterState, Input) -> Vec<Action>` is pure. It does no I/O. It returns
  intent (`Action`s), and the runtime at the edge executes them.
- Effects are behind injected traits (`MatrixTransport`, `PluginSocket`, `PropertyStore`).
  Production has the real implementations, and tests have in-memory fakes. Logic never constructs
  its own collaborators.
- The data flow is explicit and linear: `Input` → `decide` → `Action`s → runtime. There is no
  hidden global state.

## TDD, always

Every code change goes red, green, refactor:

1. Write the failing test first.
2. Run it. Confirm that it fails for the expected reason.
3. Write the minimal code to pass.
4. Run the test. Confirm that it passes.
5. Commit.

Commit often, in small steps. Many focused commits are better than one large commit. Tests use the
in-memory fakes (`MemStore`, `FakeMatrix`, fake socket). Tests never use the real network, the
real disk or the real clock.

## Totality (enforced)

Code outside tests has no `unwrap()`, `expect()`, `panic!()`, `todo!()` or `unimplemented!()`.
The workspace `Cargo.toml` makes each of them a clippy lint at the level `deny`. An operation that
can fail returns `Result` or `Option`. The workspace forbids `unsafe`.

## Formal verification (Kani, with a test over the reachable states)

Verification of the pure parts is a deliverable of its own, next to the unit tests. Do it each
time a task touches these parts, also when the issue text is short.
[`docs/verification.md`](docs/verification.md) lists each rule and the check for it. Keep it true.

- `hera-proto` codec → Kani harnesses: a round trip (`frame_bounds` finds back what
  `encode_frame` wrote) and freedom from panics over bounded inputs.
- Router, socket and transport rules → Kani cannot finish on `decide` itself (`String`,
  `BTreeMap`, `serde_json`). So put a safety rule in a small function on bytes, `bool`, integers or
  short text, and prove that function with Kani. Examples: the namespace of property keys
  (`valid_plugin_id`, `namespaced_key`), the admin gate (`command_verdict`), the token rule
  (`token_accepted`).
- The use of those functions in `decide` → the test
  `the_safety_rules_hold_in_every_reachable_state`. It runs `decide` in every state that its list
  of inputs can reach. It checks the safety rules after each step. Add a new kind of `Input` to its
  list, and a new safety rule about the connections to its checks. It is a test and no proof. Say
  so when you describe it.
- Put proofs in a module `proofs` behind `#[cfg(kani)]`, in the file of the function. Run
  `cargo kani -p hera-proto -p hera-core -p hera-rs` if you have Kani. If you do not, CI runs it. Raise the
  expected number of harnesses in `.github/workflows/verify.yml` when you add one.
- Check each new proof and each new rule of the state walk once with a wrong version of the code.
  It must fail.
- The map of connections → Verus, in the crate `hera-conn`. Change that map only through the
  functions of `hera-conn`. A new step on the map goes into that crate with a proof. Do not use
  `assume`, `admit` or `external_body` there.

## Prose

Write all prose with the skill `ste80-humanizer`: documents, READMEs, comments and doc comments,
commit messages, and the text of pull requests and issues. The main rules:

- One idea for each sentence, and short sentences.
- Active voice. Name who acts.
- Plain words, and one term for each thing.
- No dash as sentence glue and no semicolon.
- Keep every fact, number and identifier exact.

`python3 -m tools.text_check` checks the Markdown files and the Rust comments against these
rules. The git hook in `.githooks/` runs it before each commit. Turn the hook on once after a
clone: `git config core.hooksPath .githooks`.

For a commit from Claude Code the hook also wants a review stamp. Run the skill on the staged
text, stage the result, then run `python3 -m tools.review_stamp stamp`. Do not commit with
`--no-verify`.

The check is a heuristic. When it reports a quote, a name or a fixed technical term, add a line
with a reason to `.ste-allow`. Rewrite all other findings.

## Definition of done (for each task)

- A test that failed first and then passed covers each new behaviour.
- `cargo test --all --all-features` passes.
- `cargo fmt --all -- --check` and `cargo clippy --all-targets --all-features -- -D warnings` are
  clean.
- The verification harnesses are new or up to date where the task touches the codec or the
  router.
- `CHANGELOG.md` has an entry under Unreleased for each change that a plugin author or an operator
  can see, and `ROADMAP.md` is up to date. See the section about versions.
- `python3 -m tools.text_check` is clean.
- You did a code review of your own work and fixed its findings.
- The work is a commit on the current branch. The wrapper does the CI, PR and label flow. Do not
  open the PR or move labels yourself.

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
  task. Then add a note under its heading in the plan that links to the design. If not, build it.
- A bug fix or a dependency bump needs no spec, unless it changes a contract that
  [`docs/versioning.md`](docs/versioning.md) lists.
- An agent can start an EGM review without asking, but not after a small edit.
- Before a release, run `/egm:egm-drift-report docs/`. It compares the documents with the code. Fix
  what it finds, or give it to the maintainer.
- An EGM review does not replace the tests, the verification harnesses or the code review.
- If EGM is not available, as in a CI run, say in the PR that nobody did the review yet. Do not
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

Never create or change CI, secrets or deploy configuration. A person owns these, and the project
rejects such a change: `.github/**`, `*.sops.yaml`, `**/secrets/**`, `flux-system/**`,
`clusters/**`. If a task seems to need a change to one of these, stop and leave a note in the
work.

The rule is for work on a task or an issue. When the maintainer asks for a change to CI in so many
words, you can make the change. Say in the PR that the maintainer asked for it.

## Stack notes

- Rust 2021. The workspace manifest pins the MSRV. Pin crate versions (Renovate bumps them).
- SQLite (`rusqlite`) for the property store. `matrix-sdk` (SQLite store, E2EE) for the transport.
- Wire protocol: frames in the style of DaZeus, `[ascii-decimal-size]{json}`. It has `do` and
  `get` requests, `event`s for subscribers, `command` registration and a `property` store of keys
  and values with a namespace for each plugin.
- `matrix-sdk` changes often. Before you write transport code, compare its API with the current
  docs.rs pages of the pinned version.
