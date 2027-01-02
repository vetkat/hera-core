# Roadmap

This file lists the planned work. Each release ships a set of tasks from
[the implementation plan](docs/superpowers/plans/2026-06-26-hera-core.md), and each open task
links to its issue. The maintainer decides what moves from Ideas to a release.
[CHANGELOG.md](CHANGELOG.md) lists the finished work, and
[docs/versioning.md](docs/versioning.md) has the version rules.

## 0.1.0: the core, proven by a ping plugin

The first release. An E2EE Matrix bot daemon with an out-of-process plugin protocol. The goal:
the `ping` plugin answers `!ping` with `pong` in a real Matrix room.

- [x] T1: the workspace, the lints, the SUPER/SPIRALS document and CI
- [x] T2: the framing codec of `hera-proto`, with Kani proofs
- [x] T3: the message types `Request`, `Response` and `Event`
- [x] T4: the crate `hera-core` with `RouterState`, `Input` and `Action`
- [x] T5: the router handles `hello`, connect and disconnect
- [x] T6: the router handles `subscribe`, `unsubscribe` and `command`
- [x] T7: the router routes Matrix events and gates admin commands
- [x] T8: outbound requests, the queries and the namespaced property operations ([#1](https://github.com/vetkat/hera-core/issues/1))
- [x] T9: the `PropertyStore` trait, the SQLite store and the in-memory fake ([#2](https://github.com/vetkat/hera-core/issues/2))
- [x] T10: the plugin socket server ([#3](https://github.com/vetkat/hera-core/issues/3))
- [x] T11: the Matrix transport on `matrix-sdk` ([#4](https://github.com/vetkat/hera-core/issues/4))
- [x] T12: the configuration, the runtime loop and `main` ([#5](https://github.com/vetkat/hera-core/issues/5))
- [x] T13: `hera-rs`, the Rust plugin SDK ([#6](https://github.com/vetkat/hera-core/issues/6))
- [x] T14: `hera-plugin-ping` and the test of the full loop ([#8](https://github.com/vetkat/hera-core/issues/8))
- [x] T15: machine-checked proofs of the property namespace, the admin gate, the first-frame
  rule and two rules of the transport. A test goes over every reachable state of the router.
- [x] Verus proofs of the steps on the map of connections, in the crate `hera-conn`
  ([#45](https://github.com/vetkat/hera-core/issues/45))
- [x] T16: the images, the example manifests and the E2EE first-run runbook ([#10](https://github.com/vetkat/hera-core/issues/10))

Open questions for this release:

- [ ] `decide` takes `&mut RouterState`, but [SUPER/SPIRALS](docs/SUPER-SPIRALS.md) describes it
  as `decide(&RouterState, Input)`. Decide which one is right, and change the other.
- [x] T16 names a private registry and a cluster. Decide the registry and the deploy target
  again, now that the project is on GitHub. The decision: the registry is `ghcr.io`, and the
  deploy target stays out of this repository. `deploy/` holds an example.

## 1.0.0: a stable plugin protocol

From this release on, a plugin that works keeps working until 2.0.0. The maintainer decides
when the wire protocol is ready for that promise.

## Ideas

These are out of scope for 0.1.0, as the plan says.

- A limit of the bot to one Matrix space.
- A type for the map of connections that the router can change only through the functions with
  a Verus proof. See Future Improvements in
  [the design](docs/designs/verus-connections.md).
- A limit for each plugin in the queue of sends to Matrix, so that one busy plugin cannot cause
  `busy` for the others ([#48](https://github.com/vetkat/hera-core/issues/48)). Build it if the
  `busy` response is not enough.
- Calls from one plugin to another.
- Plugin SDKs for languages other than Rust.
- Plugins other than `ping`.
- An automated integration test of the E2EE path.
- A `MEMBER` event.
- A tool that changes the store passphrase of the Matrix transport while the bot does not run. It
  opens the store key with the old passphrase and wraps it with the new one, in each database
  file of the store. Until then, a new passphrase needs a new store and a new device.
- A time limit for a plugin connection that is silent, with a ping of the protocol. TCP
  keepalive already frees the plugin id of a plugin whose machine or network failed. A ping
  would also catch a plugin that is alive and does nothing.
