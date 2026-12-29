# hera-core

Hera Matrix bot — core.

[![ci](https://github.com/vetkat/hera-core/actions/workflows/ci.yml/badge.svg)](https://github.com/vetkat/hera-core/actions/workflows/ci.yml)
[![verify](https://github.com/vetkat/hera-core/actions/workflows/verify.yml/badge.svg)](https://github.com/vetkat/hera-core/actions/workflows/verify.yml)

**Documentation:** <https://vetkat.github.io/hera-core/>, the rustdoc of both crates. It includes the
[verification status](https://vetkat.github.io/hera-core/hera_proto/verification/) of the proofs and a
[guide to Kani and Verus](https://vetkat.github.io/hera-core/hera_proto/formal_methods/).

The `verify` badge is the **Kani formal-verification** gate on the `hera-proto` framing codec; each
run renders a per-proof report on its Actions page. See [`docs/verification.md`](docs/verification.md).
