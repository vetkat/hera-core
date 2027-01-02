# The Matrix transport (T11): implementation plan

This plan belongs to the design [`matrix-transport.md`](../../designs/matrix-transport.md), which has the reasons.
The work of this plan is complete. This file records the plan.

The lint rules of the workspace deny `unwrap`, `expect`, `panic!`, `todo!` and `unimplemented!`.
Each new test module carries `#[allow(clippy::unwrap_used)]`. `lib.rs` has
`#![deny(missing_docs)]`: each public item gets a `///` doc comment.

Work in these phases. Phases 1 to 6 and 8 each end with a build that passes and a commit. In
phases 3 to 5 only the tests use the new private functions and constants, so clippy reports dead
code for those commits. The plan expects that, and it ends in phase 6. Do not add `pub` or an `allow`
for it. No file under `.github/` changes, and the crate gets no cargo feature.

1. Files 1 to 3: the new versions. Check: `cargo test --all --all-features` passes. The tests of
   the property store are the check of the new `rusqlite`. The job `kani` of the pull request
   must stay green with the new lock file. If it does not, stop and leave a note: a task must
   not change the workflow files.
2. File 4: the trait, and the fake cases with a fake whose `send` records nothing, whose
   `members` gives an empty list, and whose setters do nothing. All three fake cases fail. Then
   write the fake.
3. File 5, inbound, with `pub mod matrix;` in file 6: the inbound cases first, with an
   `is_current` that gives `true` and three functions that give `None`. The cases that expect an
   input fail, and case 9. Then write the functions.
4. File 5, the link: the link cases first, with a `link_input` that gives `None`. Cases 1 and 2
   fail. Then write it.
5. File 5, outbound: the outbound cases first, with an `outgoing` that gives an error. All but
   case 6 fail. Then write it.
6. File 5, `MatrixConfig` with config case 1, first with `#[derive(Debug)]`: the case fails. Then
   write `Debug` by hand. Then `MatrixClient`, `connect`, `run_sync` and the trait
   implementation. No test runs the last four. Check: `cargo build --all --all-features` and
   `cargo test --all --all-features`.
7. The check of the tests from the Verification Plan.
8. Files 7 to 13. Check: the lint commands of the Verification Plan.
9. A review of the whole change against this design and the project rules.

The title of the pull request is `feat(core): Matrix transport on matrix-sdk`.

## Target Files to Create/Modify

### 1. `Cargo.toml` (Modify)

* **Scope**: `[workspace.dependencies]`.
* **Proposed Changes**: `rusqlite = { version = "0.43", features = ["bundled"] }`, and a new line
  `matrix-sdk = { version = "0.21", default-features = false, features = ["e2e-encryption", "sqlite", "rustls-aws-lc-rs"] }`.

### 2. `crates/hera-core/Cargo.toml` (Modify)

* **Scope**: the dependencies of the crate.
* **Proposed Changes**: `matrix-sdk.workspace = true`.

### 3. `Cargo.lock` (Modify)

* **Scope**: the whole file.
* **Proposed Changes**: what `cargo build` writes for files 1 and 2.

### 4. `crates/hera-core/src/traits.rs` (Modify)

* **Scope**: the effect traits.
* **Proposed Changes**: add `MatrixTransport` from the Technical Plan, with doc comments that
  state the rules of the section "The trait", and `FakeMatrix` from the section "The fake". The
  file gets a test module for the fake cases.

**Fake cases** (`#[tokio::test]`):

1. Two `send` calls: `sent()` gives the two actions in order.
2. `members` of a room that the test set gives its list. Of another room, an empty list.
3. While the fake is set to fail, `send` and `members` return an error and `sent()` stays empty.
   After `set_failing(false)`, one `send` succeeds and `sent()` holds that one action.

### 5. `crates/hera-core/src/matrix.rs` (Create)

* **Scope**: the transport.
* **Proposed Changes**: in this order:
  1. the constants `MAX_AGE`, `SEND_TIMEOUT` (30 seconds) and `SYNC_RETRY` (5 seconds)
  2. `is_current` and the three inbound functions
  3. `link_input`
  4. `Outgoing` and `outgoing`
  5. `MatrixConfig`
  6. `MatrixClient`
  7. the tests

The tests build an event of the SDK from JSON with `serde_json::from_value`, so they need no
homeserver. The id of the bot in the tests is `@hera:hs`, and the other sender is `@a:hs`. The
room is `!r:hs`, the event is `$e1:hs` and a target event is `$t1:hs`. Each event has the time stamp
`1_000_000`, and `now_ms` is `1_000_000` unless the case says another value. A message fixture
has the fields `type`, `event_id`, `sender`, `origin_server_ts` and `content`.

The lint rules deny `panic!` in tests too. So a test takes a value out of an enum with
`assert!(matches!(…))`, as `router.rs` does, or with a helper of the test module that gives an
`Option`.

**Inbound cases** (plain `#[test]`):

1. A text message from `@a:hs` gives `Message` with the room, the sender, the body and the event
   id, and `None` for `formatted_html` and `thread_root`.
2. A text message with an HTML body in a thread gives both fields.
3. A text message from `@hera:hs` gives `None`.
4. A message of type `m.notice`, and one of type `m.image`, give `None`.
5. A message with the relation `m.replace` gives `None`. The fixture has `m.new_content` too.
   the SDK refuses an edit without it.
6. A reaction gives `Reaction` with the target and the key. One from the bot gives `None`.
7. A redaction with the target at the top of the event gives `Redaction`. One with the target in
   the content gives the same. One from the bot gives `None`.
8. With `now_ms` = `1_000_000 + 120_000`, a message, a reaction and a redaction each give an
   input. With one millisecond more, each gives `None`.
9. `is_current(1_000_000, 1_000_000 + 120_000)` is true. With one millisecond more in the event,
   it is false. `is_current(0, u64::MAX)` and `is_current(u64::MAX, 0)` are false and do not
   overflow.
10. A text message with a formatted body whose format is not HTML gives `Message` with `None`
    for `formatted_html`.
11. A text message with the relation `m.in_reply_to` gives `Message`, with `None` for
    `thread_root`.

The rule "neither place has the id" of a redaction: try such an event in a test. If the SDK
refuses to read it, the branch has no case, and a comment in the code says so.

**Link cases** (plain `#[test]`):

1. Down and a sync that worked give `Connected`.
2. Up and a sync that failed give `Disconnected`.
3. Up and worked, and down and failed, give `None`.

**Outbound cases** (plain `#[test]`). Cases 1 to 4 compare the whole JSON of the content with
the expected JSON. So a field that the design does not name, such as a mention, fails the case.

1. `Message` gives `{"msgtype":"m.text","body":…}`.
2. `MessageFormatted` gives the plain body, the format `org.matrix.custom.html` and the HTML
   body.
3. `Reply` gives the body and `m.relates_to` with `m.in_reply_to` and the event id.
4. `React` gives `m.relates_to` with `rel_type` `m.annotation`, the event id and the key.
5. `Redact` gives `Outgoing::Redaction` with the target and `Some(reason)`. Without a reason,
   `None`.
6. Each of the five actions with the room `room` gives an error (`is_err()`). `Reply`, `React`
   and `Redact` with the room `!r:hs` and the event `event` give an error.

**Config cases** (plain `#[test]`):

1. A `MatrixConfig` with the access token `tok-SECRET`, the passphrase `pass-SECRET` and the
   recovery key `Some("key-SECRET")`: its `Debug` text does not contain `SECRET`, and contains
   the user id.

### 6. `crates/hera-core/src/lib.rs` (Modify)

* **Scope**: the module list.
* **Proposed Changes**: add `pub mod matrix;` with a doc comment.

### 7. `crates/hera-core/src/README.md` (Modify)

* **Scope**: all sections.
* **Proposed Changes**: the Overview names `matrix.rs`, links this design in its list of
  designs, and says that only the runtime is not in the directory yet. Interface gets
  `MatrixTransport`, `MatrixConfig`, `MatrixClient` and `FakeMatrix`.

  Invariants gets the rules of the sections "Inbound: from an event to an input", "The state
  of the link" and "Outbound: from an action to a request". It also gets the rule that
  `matrix.rs` is the only file that names a type of the SDK. Its paragraph "Known limits" gets
  four items:
  * a message that the bot decrypts late
  * a command during a long stop or network fault
  * the quoted text of a reply
  * a reply in a thread

  Side Effects gets the network, the clock and the store directory. Verification says which
  functions no test runs.

### 8. `crates/hera-core/README.md` (Modify)

* **Scope**: the sentence "For now it holds …" and the list of the contents of `src`.
* **Proposed Changes**: add the Matrix transport to both.

### 9. `crates/README.md` (Modify)

* **Scope**: the sentence that describes `hera-core`.
* **Proposed Changes**: add the Matrix transport.

### 10. `README.md` (Modify)

* **Scope**: the sentence "The runtime and the Matrix transport are not written yet", and Global
  Side Effects.
* **Proposed Changes**: only the runtime is not written yet. Global Side Effects gets the
  network and the store directory.

### 11. `CHANGELOG.md` (Modify)

* **Scope**: Unreleased, Added.
* **Proposed Changes**: the Matrix transport, with the rules that an operator sees. The bot
  ignores its own events, events that are not current, edits, and all that is not plain text. It
  uses an access token and a device id from the configuration, and never the password.

### 12. `ROADMAP.md` (Modify)

* **Scope**: the line of T11.
* **Proposed Changes**: tick it.

### 13. `docs/superpowers/plans/2026-06-26-hera-core.md` (Modify)

* **Scope**: notes under four headings.
* **Proposed Changes**:
  * Under "Task 11": this design replaces the shape in the plan, with a link. The status line of
    this design changes to "Accepted" in the same pull request.
  * Under "Task 12": the configuration fills `MatrixConfig`. It differs from the `Config` of the
    plan: a user id, a device id and an access token replace the user name and the password; a
    store passphrase and a recovery key are new; `store_path` is `store_dir`. `run_sync` takes
    `&self`, not `self`, and returns only with an error; the process then ends. The trait has no
    `joined_rooms`. `send` and `members` can take 30 seconds, so the main loop must not wait for
    them, and the order of the sends of one plugin must stay. `FakeMatrix` can fail, for the
    tests of the error paths; it cannot wait. One `Arc<MatrixClient>` serves the trait and
    `run_sync`. To stop the sync, drop the future of `run_sync`.
  * Under "Task 15": check that Kani builds `hera-core` with the SDK. If not, put `matrix.rs`
    behind a feature.
  * Under "Task 16": the build stage of the image needs a C compiler, and perhaps `cmake`, for
    the TLS library. The runbook gets the manual login: one `POST /_matrix/client/v3/login` with
    the password, a device id and the device name `hera`. The Secret gets the access token, the
    store passphrase and the recovery key; the plan's password goes out. The operator joins the
    bot to its rooms and sets up cross-signing with another Matrix client, and logs that client
    out afterwards. Decide on a liveness check, and on an exception from the rate limit of the
    homeserver for the bot. The steps of the manual test: start and see the joined rooms in the
    log; send a command in an encrypted room and get the answer; restart twice, and check that
    the account has the device of the configuration and no other, that it still shows as
    verified, and that the log of the second start has no error of the recovery key; send a
    command during a short restart and get the answer; stop for three minutes, send a command,
    start, and get no answer; cut the network for five minutes and see the plugin events
    `DISCONNECT` and `CONNECT`, once each.

## Verification Plan

* **Compilation/Build**: `cargo build --all --all-features`
* **Unit Tests**: `cargo test --all --all-features`.
* **E2E/Integration**: none in this task. The manual test is T16.
* **Check of the tests**: Do this once, by hand. Eleven changes, each undone before the next.
  Commit before the first one.
  1. Remove the check of the sender from `message_input`. Inbound case 3 must fail.
  2. Remove the check of the message type. Inbound case 4 must fail.
  3. Remove the check for an edit. Inbound case 5 must fail.
  4. Remove the age rule from `reaction_input`. Inbound case 8 must fail.
  5. Make `is_current` accept each time stamp after `now_ms`. Inbound case 9 must fail.
  6. In `outgoing`, build a `Reply` without its relation. Outbound case 3 must fail.
  7. Make `link_input` give `Connected` for each sync that worked. Link case 3 must fail.
  8. Make `link_input` give `Disconnected` for each sync that failed. Link case 3 must fail.
  9. Remove the check of the sender from `reaction_input`. Inbound case 6 must fail.
  10. Remove the check of the sender from `redaction_input`. Inbound case 7 must fail.
  11. Show the access token in the `Debug` of `MatrixConfig`. Config case 1 must fail.
* **Static Analysis & Linting**: `cargo fmt --all -- --check`,
  `cargo clippy --all-targets --all-features -- -D warnings`,
  `RUSTDOCFLAGS="-D rustdoc::broken_intra_doc_links" cargo doc --no-deps --all-features`,
  `npx --yes markdownlint-cli@0.50.1 '**/*.md' --ignore target`
* **Formal verification**: None for T11. It changes neither the codec nor the router.
