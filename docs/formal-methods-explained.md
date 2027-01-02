# How Kani and Verus work

This guide explains the two proof tools for Hera: what each one does, how they differ, and where
Hera uses them. [`verification.md`](verification.md) lists what this repository proves today.

## The short version

- A test checks your code for the examples that you wrote.
- Kani checks that your code cannot panic or break an assertion, for each input up to a size
  bound. It does this automatically.
- Verus checks that your code meets a specification that you write, for each input of any size.
  It turns the specification into formulas for a theorem prover.

A test samples the inputs. A proof tool covers them.

## Kani: bounded model checking

Kani explores all executions of Rust code over symbolic inputs, up to a bound. It is the easier
tool to start with. You write a function that looks like a test, and Kani does the rest.

How it works:

1. You mark a harness with `#[kani::proof]`. You make inputs with `kani::any()`. Such an input
   stands for each possible value of its type at the same time.
2. Kani compiles your code, and all the code that it calls, and gives the result to CBMC. CBMC is
   a model checker. It writes the question "can any execution reach a bad state?" as one large
   SAT/SMT formula.
3. The solver proves that no execution fails (`VERIFICATION SUCCESSFUL`), or it finds one that
   fails. Then it gives you a counterexample: the exact bytes that break the code.

Kani checks these things with no specification from you: no panic, no arithmetic overflow, no
index out of bounds, no failed `assert!`, and no reachable `unreachable` code.

| Construct | Meaning |
|---|---|
| `kani::any::<T>()` | A symbolic value. Kani considers all values of `T` at once. |
| `kani::assume(cond)` | A limit on the symbolic input. Kani explores only the cases where `cond` holds. |
| `assert!(cond)` | A property that Kani must prove on each path. |
| `#[kani::unwind(n)]` | Unroll each loop `n` times. This is the bound. |
| `kani::cover!(cond)` | A check that some path can reach `cond`. |

Kani has two limits.

The first limit is the bound. Kani explores loops and inputs only up to the bound that you give.
A proof with `#[kani::unwind(8)]` over a buffer of 8 bytes holds for all inputs of that size, not
for all inputs. You choose a bound that is large enough to reach each branch. The logic of Hera's
framing codec does not depend on the length, so small bounds reach all of its behavior.

The second limit is cost. CBMC reasons about all that the code touches, and that includes the
heap. Code that builds a `String` or a `Vec`, or that calls `to_string`, `parse` or `from_utf8` on
symbolic data, gives very large formulas. The solver may never finish. Hera met this limit twice:

- The first round-trip proof went through `decode_frame`, which returns a `String`. It ran for
  more than 11 minutes and timed out. The fix was `frame_bounds`, a function that allocates
  nothing and returns indices. Its proofs run in seconds.
- Kani gave no result in 12 minutes on parts of the router's `decide`, which works on `String`,
  `BTreeMap` and `serde_json::Value`.

So give Kani small functions that allocate little.

To run it:

```sh
cargo install --locked kani-verifier   # needs a current Rust; Kani then uses its own toolchain
cargo-kani setup                        # downloads CBMC + Kani's compiler (~1 GB)
cargo kani -p hera-proto -p hera-core -p hera-rs   # run all proofs
cargo kani -p hera-proto --harness <name>
```

## Verus: deductive verification

Verus proves that a Rust program meets a specification that you write, for all inputs, with no
size bound. It can do more than Kani and it asks more of you. It can prove that a function gives
the right result and that a data structure keeps its invariants. You must help it with
annotations.

How it works:

1. You give a function a contract. `requires` states what must be true on entry. `ensures` states
   what the function promises on exit. A loop gets an `invariant`, which stays true in each
   iteration.
2. Verus turns each function and its contract into verification conditions. These are formulas
   that say: if the preconditions hold, the postconditions follow.
3. An SMT solver, Z3, tries to prove the formulas. If it can, the function is correct for each
   input of any size. If it cannot, Verus points at the assertion or postcondition that it could
   not prove. It gives no counterexample.

| Construct | Meaning |
|---|---|
| `requires P` | A precondition. Callers must guarantee `P`. |
| `ensures Q` | A postcondition. The function guarantees `Q` on return. |
| `invariant I` | A loop invariant. It is true before and after each iteration. |
| `spec fn` | A specification function. It is mathematics for contracts, not code that runs. |
| `proof fn`, `assert(P) by { … }` | Code that only helps Z3. The compiler removes it. |
| `ghost`, `tracked` | Values that exist only for the proof, not when the program runs. |

Verus can prove things that Kani cannot state as a bounded check. Two examples: "this function
returns a sorted list for inputs of any length", and "this invariant holds across each state
change of a state machine". The rules of Hera's router about its connections have the second
form.

Verus has a cost. It verifies a subset of Rust. To use it on existing code, you usually add
`spec` functions and contracts. Sometimes you also change the code so that Z3 can follow the
logic. That takes time to learn and to do.

## Kani and Verus side by side

| | Kani | Verus |
|---|---|---|
| Method | Bounded model checking: all inputs up to a size | Deductive proof with an SMT solver |
| Coverage | All inputs up to a bound | All inputs, with no bound |
| You write | A harness with symbolic inputs, like a test | Contracts: `requires`, `ensures`, `invariant` |
| Effort | Low. Most of the work is automatic. | Higher. You guide the proof. |
| Good for | No panic, no overflow, assertions, memory safety | Correct results, invariants, state machines |
| When it fails | A counterexample | "Could not prove X" |
| Solver | CBMC with SAT/SMT | Z3 (SMT) |
| Limits | Heap data, `String` and `Vec` can stop the solver. The bound must reach each branch. | Annotations to write. A subset of Rust. |

Use Kani to rule out crashes in a small function at a low cost. Use Verus when you must prove
that a function gives the right result, or that an invariant always holds. The two tools do
different work, and a project can use both.

## How Hera uses them

- The framing codec of `hera-proto` uses Kani. The codec is a function on bytes. Kani proves the
  round trip, the split of a stream into frames and the errors. It also proves that a part of
  a frame gives no frame, and that the code does not panic. The `kani` job in CI runs these proofs on each pull
  request.
- The safety rules of `hera-core` use Kani on small functions. Each rule that Kani can check is
  a function of its own on bytes, `bool`, integers or short text. The rules are the
  token rule, the key namespace of a plugin and the admin gate. The size rule of the first
  frame, the age rule and the link rule are such functions too.
- A test checks that the router uses those functions. The test
  `the_safety_rules_hold_in_every_reachable_state` runs `decide` in each state that a fixed list
  of inputs can reach, and checks ten rules after each step. It is a test, not a proof.
- The steps on the router's map of connections use Verus. The crate `hera-conn` has four
  functions: connect, disconnect, claim a plugin id, and forget closed connections. Verus proves
  for any number of connections that each one changes only the connections that it names, and
  that no two connections get the same plugin id. Kani gave no result on these rules.

[`verification.md`](verification.md) has the list of each rule and its check.

## More to read

- Kani: <https://model-checking.github.io/kani/>
- Verus: <https://verus-lang.github.io/verus/guide/>
- The fastest way to learn both is to run them. Make an `assert!` false and read the
  counterexample from Kani. Make an `ensures` weaker and read what Verus reports.
