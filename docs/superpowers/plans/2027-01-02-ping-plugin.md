# `hera-plugin-ping`: implementation plan

This plan belongs to the design [`ping-plugin.md`](../../designs/ping-plugin.md), which has the
reasons, the step lists and the variables. It replaces the text of Task 14 in the
[first plan](2026-06-26-hera-core.md).

## Target files

1. `Cargo.toml`: the member `crates/hera-plugin-ping`.
2. `crates/hera-plugin-ping/Cargo.toml` (new): a library and a binary with the name
   `hera-plugin-ping`. It has `version.workspace = true` and `[lints] workspace = true`.
   Dependencies: `hera-rs`, `tokio`, `tracing`, `tracing-subscriber`, `thiserror`.
   Dev-dependencies: `hera-proto`, `serde_json`, and `tokio` with `test-util`.
3. `crates/hera-plugin-ping/src/lib.rs` (new): `Reply`, `answer`, `serve`, `Config`,
   `ConfigError`, `Lookup`, and the scripted core of the tests.
4. `crates/hera-plugin-ping/src/main.rs` (new): the binary.
5. `crates/hera-core/Cargo.toml`: the dev-dependency `hera-plugin-ping`.
   `crates/hera-core/src/lib.rs`: `#[cfg(test)] mod ping_tests;`.
   `crates/hera-core/src/ping_tests.rs` (new): the test of the full loop.
6. Documents: `crates/hera-plugin-ping/README.md` (new, with how to run the plugin and the
   need for a supervisor), `crates/README.md`, `README.md`, `CHANGELOG.md`, `ROADMAP.md`
   (tick T14), and a note under Task 14 of the first plan that links to the design.

## Steps

Each step is test first: write the test, see it fail for the expected reason, write the code,
see it pass, commit. Each async test runs on the paused clock of tokio, with a time limit.

1. **`answer`.** Tests:
   - A `Command` with the keyword `ping` gives a reply with its room, its event id and the
     body `pong`.
   - Arguments after `ping` do not change the answer.
   - A `Command` with another keyword gives nothing.
   - A `Message`, `Connect` and an event that the SDK does not know give nothing.
2. **`Config`.** Tests:
   - A token and no address give the default address.
   - A token and an address give both.
   - No token, an empty token and a token that is not text are errors.
   - An address that is not text is an error.
   - The `Debug` text has no token.
3. **`serve`.** A scripted core over a stream in memory. Tests:
   - The first request registers `ping` with the default options.
   - A `COMMAND` event gives a `reply` request with the room, the event id and `pong`.
   - `busy` for a reply does not end `serve`, and the next command gets its reply.
   - A failure response to the registration ends `serve` with an error that is not fatal.
   - The end of the connection ends `serve` with an error that is fatal.
4. **The binary.** `main.rs`, after the pattern of the `main.rs` of the core. Run it once by
   hand with an empty environment: it must exit with code 2.
5. **The full loop.** `ping_tests.rs`, with the cases of the design.
6. **Mutation checks.** Commit first. For each rule, one wrong version of the code must make
   a test fail. The pull request lists them.
7. **The documents** of target 6.

## Checks before the pull request

`cargo fmt --all -- --check`, `cargo clippy --all-targets --all-features -- -D warnings`,
`cargo test --all --all-features`, `cargo doc` with `-D rustdoc::broken_intra_doc_links`,
markdownlint, `python3 -m tools.text_check`, and a scan of the diff for private names and
addresses.
