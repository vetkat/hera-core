# `hera-rs`, the plugin SDK: implementation plan

This plan belongs to the design [`plugin-sdk.md`](../../designs/plugin-sdk.md), which has the
reasons, the signatures, the step lists and the limits. It replaces the text of Task 13 in the
[first plan](2026-06-26-hera-core.md).

## Target files

1. `Cargo.toml`: the member `crates/hera-rs`.
2. `crates/hera-rs/Cargo.toml` (new): `version.workspace = true`, which
   `tools/check-version.sh` requires, and `[lints] workspace = true`. Dependencies:
   `hera-proto`, `tokio`, `serde_json`, `thiserror`, `tracing`, `socket2`. Dev-dependency:
   `tokio` with `test-util`.
3. `crates/hera-rs/src/lib.rs` (new): `#![deny(missing_docs)]`, the crate text with the loop
   of the design as a `no_run` example, and the public names.
4. `crates/hera-rs/src/error.rs` (new): `Error`, `is_busy`, `is_fatal`.
5. `crates/hera-rs/src/wire.rs` (new), the pure part: the request builders, the response
   readers, `Inbox` and `Inbound`.
6. `crates/hera-rs/src/event.rs` (new): `PluginEvent` and `from_event`.
7. `crates/hera-rs/src/backoff.rs` (new): `retry_delay`, with the Kani harness in a module
   `proofs` behind `#[cfg(kani)]`.
8. `crates/hera-rs/src/client.rs` (new): `Hello`, `CommandOptions`, `Plugin`, `handshake`,
   `request`, `next_event` and the 16 methods.
9. `crates/hera-rs/src/connect.rs` (new): `open`, `connect`, `Connector`.
10. `crates/hera-core/Cargo.toml`: the dev-dependency `hera-rs`.
    `crates/hera-core/src/lib.rs`: `#[cfg(test)] mod sdk_tests;`.
    `crates/hera-core/src/sdk_tests.rs` (new): the test against the real core.
11. `.github/workflows/verify.yml`: `-p hera-rs` in the Kani command, and 20 expected
    harnesses. The design says why this task changes a protected path.
12. Documents: `crates/hera-rs/README.md` (new), `README.md`, `CHANGELOG.md`, `ROADMAP.md`
    (tick T13), `docs/verification.md` (the new harness), `CLAUDE.md` (the Kani command), and
    a note under Task 13 of the first plan that links to the design.

## Steps

Each step is test first: write the test, see it fail for the expected reason, write the code,
see it pass, commit. A test module has
`#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]`. Each async test uses
`#[tokio::test(start_paused = true)]` and a time limit.

1. **The crate and `retry_delay`.** Tests: 0 failures give zero, 1 gives 1 second, 2 give 2,
   7 and `u32::MAX` give 60. Then the Kani harness with the rules of the design: no panic, at most 60 seconds, at least
   1 second after a failure, and never a shorter wait after one failure more.
2. **`Error`.** Tests: `is_busy` is true only for `Failed` with the text `busy`; `is_fatal`
   is true for the five kinds of the design and false for `Failed` and `TooLarge`.
3. **The request builders.** One test for each of the 16 operations compares the request with
   the wire table of the design. `redact` without a reason has two parameters.
   `CommandOptions` with no rooms has no key `rooms`.
4. **The response readers.** Tests for each field of the table: the good value, the field
   that is absent, the wrong type, and `success: false`. `property_get` reads `null` as
   `None`.
5. **`Inbox`.** Tests: a response, an event, two frames in one chunk, each split of a stream
   of frames, line ends in front, only line ends (the buffer stays empty), bytes that are no
   frame, JSON that is neither response nor event, and a frame with a size over the limit.
6. **`PluginEvent::from_event`.** Tests for each variant, more parameters at the end, a
   parameter of the wrong type (gives `Other`), and an unknown name.
7. **`handshake`.** A scripted core over `tokio::io::duplex`. Tests: `ok` gives a client and
   the hello was the first frame; a close gives `Refused`, also inside the frame of the response; `success: false` gives `Failed`;
   a stream whose read or write fails with `ConnectionReset`, `ConnectionAborted` or
   `BrokenPipe` gives `Refused`; the `Debug` text of `Hello` has no token.
8. **`request`.** Tests: a response; two events before the response stay in order for
   `next_event`; a wrong `did` gives `Protocol` and then `Unusable`; the 64 characters
   exception; a close gives `Closed`, also inside a frame; a request over 1 MiB gives
   `TooLarge` and the client stays usable; `busy`; a cancelled call gives `Unusable`;
   `Overrun`.
9. **`next_event`.** Tests: an event; a response with no request gives `Protocol`; the queue
   is given out on a client that is not usable, and then `Unusable`; a cancelled call loses
   no event, with a frame that arrives in two parts.
10. **The 16 methods.** One test for each against the scripted core, which answers with the
    response of the real core.
11. **`Connector`.** The private function with a source of streams. Tests on the paused
    clock: the first try has no wait; the waits are 1, 2 and 4 seconds after three refusals;
    a core that never answers costs 15 seconds for each try; a connection that lasted less
    than 60 seconds counts as a failure; one that lasted 60 seconds sets the count to zero;
    a cancelled call keeps the count; a `reconnect` with no time of a good hello has no
    wait; a refused try and then a good one cost 1 second; `reconnect` closes the old stream before the source
    gives a new one.
12. **The real core.** `sdk_tests.rs`, with the rows of the test table of the design.
13. **Mutation checks.** Commit first. For each rule, one wrong version of the code must make
    a test fail. The pull request lists them.
14. **The Kani job and the documents.** Run Kani on the three crates in the image of the job
    and note the time. Then the documents of target 12.

## Checks before the pull request

`cargo fmt --all -- --check`, `cargo clippy --all-targets --all-features -- -D warnings`,
`cargo test --all --all-features`, `cargo doc` with `-D rustdoc::broken_intra_doc_links`,
markdownlint, and a scan of the diff for private names and addresses.
