# How Kani and Verus work

A plain-language guide to the two formal-methods tools Hera uses, why they're different, and how they
fit together. For the concrete list of what's actually proven in this repo, see
[`verification.md`](verification.md).

## The one-sentence version

- **Tests** check that your code is correct for the *examples you wrote*.
- **Kani** checks that your code can't panic / can't violate an assertion for *every input up to a size
  bound* — automatically, by trying all of them symbolically.
- **Verus** checks that your code meets a *specification you write* for *every input, unbounded* — by
  translating proof obligations to a theorem prover.

Tests sample the input space; formal methods cover it.

---

## Kani — bounded model checking

**What it is:** a tool that proves the absence of certain bugs in Rust by exploring *all* executions
over symbolic inputs, up to a bound. It's the easier of the two to adopt — you write something that
looks like a test, and Kani does the rest.

**How it works under the hood:**

1. You mark a harness with `#[kani::proof]` and create *nondeterministic* inputs with `kani::any()` —
   think "a value that is simultaneously every possible value of its type."
2. Kani compiles your code (and everything it calls) to an intermediate form and hands it to **CBMC**,
   a model checker, which encodes "could any execution reach a bad state?" as a giant **SAT/SMT**
   formula.
3. The solver either proves no execution fails (**VERIFICATION SUCCESSFUL**) or finds one that does and
   hands back a **concrete counterexample** (the exact bytes that break it).

**What it checks automatically** (no spec needed): no panics, no arithmetic overflow, no out-of-bounds
indexing, no failed `assert!`, and `unreachable` code really is unreachable.

**The building blocks:**

| Construct | Meaning |
|---|---|
| `kani::any::<T>()` | a symbolic value — Kani considers all of them at once |
| `kani::assume(cond)` | constrain the symbolic input (only explore cases where `cond` holds) |
| `assert!(cond)` | a property Kani must prove holds on every explored path |
| `#[kani::unwind(n)]` | unroll loops `n` times — **this is the "bound"** |
| `kani::cover!(cond)` | check that some path *can* reach `cond` (a reachability/sanity check) |

**The catch — "bounded":** Kani only explores loops/inputs up to the bound you give. A proof with
`#[kani::unwind(8)]` over an 8-byte buffer says "correct for all inputs in that envelope," not "for all
inputs ever." You choose bounds big enough to exercise every branch. For Hera's framing codec the logic
is uniform in length, so small bounds cover all the real behaviour.

**The other catch — cost:** CBMC reasons about *everything* the code touches, including the heap. Code
that allocates and manipulates `String`/`Vec` or calls things like `to_string`/`parse`/`from_utf8` over
symbolic data produces enormous formulas and may never finish. **This bit us directly:** the original
round-trip proof through the `String`-returning `decode_frame` ran 11+ minutes and timed out. The fix
was to extract `frame_bounds` — an *allocation-free* core that returns indices — and verify that
instead; the proofs then run in seconds. **Lesson: give Kani pure, allocation-light functions.**

**Running it:**

```sh
cargo install --locked kani-verifier   # needs a current Rust; Kani then uses its own toolchain
cargo-kani setup                        # downloads CBMC + Kani's compiler (~1 GB)
cargo kani -p hera-proto                # run all proofs
cargo kani -p hera-proto --harness <name>
```

---

## Verus — deductive verification

**What it is:** a tool that proves a Rust program meets a **specification you write**, for *all* inputs
with *no size bound*. It's more powerful and more demanding than Kani: it can prove full functional
correctness and data-structure invariants, but you have to help it with annotations.

**How it works under the hood:**

1. You annotate functions with a **contract**: `requires` (what must be true on entry) and `ensures`
   (what you promise on exit). Loops get `invariant`s (what stays true each iteration).
2. Verus translates each function plus its contract into **verification conditions** — logical formulas
   that say "if the preconditions hold, the postconditions follow."
3. It discharges those formulas with an **SMT solver (Z3)**. If Z3 proves them, the function is verified
   for every input, unbounded. If not, Verus points at the assertion or post-condition it couldn't
   prove (no concrete counterexample like Kani — it tells you what it *couldn't* establish).

**The building blocks:**

| Construct | Meaning |
|---|---|
| `requires P` | precondition — callers must guarantee `P` |
| `ensures Q` | postcondition — the function guarantees `Q` on return |
| `invariant I` | a loop invariant — true before and after every iteration |
| `spec fn` | a pure *specification* function — math, not runtime code; used inside contracts |
| `proof fn` / `assert(P) by { … }` | proof-only code that helps Z3 along; **erased at compile time** |
| `ghost` / `tracked` | values that exist only for the proof, not at runtime |

**The power:** because it's deductive (not "try all inputs up to N"), Verus proves things Kani
fundamentally can't express as a bounded check — e.g. "this function returns a sorted list **for inputs
of any length**," or "this invariant holds across **every** state transition of a state machine." That's
exactly the shape of Hera's router invariants (see below).

**The cost:** Verus verifies a **subset** of Rust and expects code written in a verification-friendly
style. Retrofitting it onto existing code usually means adding `spec` functions, contracts, and
sometimes restructuring so Z3 can follow the reasoning. It's a real engineering investment and a
learning curve — the payoff is unbounded, specification-level guarantees.

---

## Kani vs Verus at a glance

| | **Kani** | **Verus** |
|---|---|---|
| Style | Bounded model checking (try all inputs ≤ N) | Deductive proof (SMT) |
| Coverage | All inputs **up to a bound** | All inputs, **unbounded** |
| You write | A harness with symbolic inputs (test-like) | Contracts: `requires`/`ensures`/`invariant` |
| Effort | Low — mostly automatic | Higher — you guide the proof |
| Best at | Panic-freedom, overflow, assertions, memory safety | Functional correctness, invariants, state machines |
| On failure | Concrete counterexample | "couldn't prove X" |
| Backend | CBMC + SAT/SMT | Z3 (SMT) |
| Watch out for | Heap/`String`/`Vec` blow up the solver; bound must cover all branches | Annotation burden; restricted Rust subset |

**Rule of thumb:** reach for **Kani** to cheaply rule out crashes/UB on a pure function; reach for
**Verus** when you need to prove a function *does the right thing* or that an invariant holds for all
time. They're complementary, not competing.

---

## How Hera uses them

- **`hera-proto` framing codec → Kani.** A pure byte function; Kani proves round-trip, streaming-split,
  prefix-incompleteness, error handling, and panic-freedom. Already live and CI-gated.
- **`hera-core` router → planned (Verus, with a Kani fallback).** The pure `decide` function carries two
  safety invariants — **property-key namespacing** (a plugin can only touch `<plugin_id>.*` keys) and
  **admin gating** (no `admin_only` command dispatched to a non-admin). These are *all-states*
  properties, which is Verus's sweet spot — so they're added once the router logic exists (after tasks
  T7/T8). If Verus proves disproportionately heavy on the collection-rich router, the same invariants
  can be expressed as Kani harnesses over the pure `decide` (a tractable target, like `frame_bounds`);
  the spec permits either. The decision is recorded in [`verification.md`](verification.md) when made.

## Going deeper

- Kani — <https://model-checking.github.io/kani/>
- Verus — <https://verus-lang.github.io/verus/guide/>
- Both are best learned by running them: change an `assert!` so it's false and watch Kani hand you the
  counterexample; weaken an `ensures` and watch Verus complain.
