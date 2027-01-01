# hera-conn

The connections of the router, and the steps that change the map of connections. Verus proves
each step. The design is
[`docs/designs/verus-connections.md`](../../docs/designs/verus-connections.md).

## Interface

- `ConnId`, `Connection`, `CommandReg`: the types of a connection. `hera-core::state` exports
  them again.
- `connect(connections, id)`: adds a connection with no plugin id.
- `disconnect(connections, id)`: removes a connection.
- `claim(connections, me, want) -> bool`: gives the connection `me` the plugin id `want`, and
  makes it authenticated. It refuses when `me` is not a connection, when `me` has a plugin id,
  or when another connection has the id `want`.
- `forget(connections, closed)`: removes each connection in `closed`.

## Invariants

Verus proves these, for any number of connections:

- Each function changes only the connections that it names.
- If no two connections had the same plugin id before a call, none have after it.
- `claim` gives true exactly in the case above, and on false it changes nothing.
- `forget` removes each id that it gets, and no other.

Verus does not check the caller. The caller must give a map whose plugin ids are apart. The map
stays that way when the caller changes it only through these functions.

## Side effects

None. The functions change only the map that they get.

## How to run the proofs

```sh
cargo verus verify -p hera-conn
```

[`docs/verification.md`](../../docs/verification.md) says how to install Verus. A normal
`cargo build` removes the specifications and builds plain Rust.

## Rules for a change

- Do not add `assume`, `admit`, an `axiom fn`, or an `external` or `verifier::` attribute. The
  CI job refuses them.
- When the number of verified items changes, change the expected number in
  `.github/workflows/verify.yml`.
- Keep the code plain: Verus uses an older Rust than the workspace.
