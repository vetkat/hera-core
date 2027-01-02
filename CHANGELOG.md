# Changelog

All notable changes to Hera are in this file. The format follows
[Keep a Changelog 1.0.0](https://keepachangelog.com/en/1.0.0/), and the project uses
[semantic versioning](https://semver.org/spec/v2.0.0.html). The version rules for this project
are in [docs/versioning.md](docs/versioning.md).

An entry describes a change that a plugin author or an operator of the bot can see.

## [Unreleased]

### Added

- The binary `hera`. It reads its configuration from the environment variables `HERA_*`, and
  joins the router, the plugin socket, the Matrix transport and the property store. The
  [README](README.md#run-the-bot) lists the variables.
- The plugin token must have 32 to 1024 printable ASCII characters, with no space, quote or
  backslash.
- The responses to `property`: `value` for `get` (`null` when the key does not exist), `keys`
  for `keys`, without the plugin id in front. A store error gives the failure `store error`.
- The response to `members` has the fields `members`, sorted, and `room`. It can come after the
  responses to later requests: pair it with the request by `room`. The failures are
  `members failed` and `busy`.
- The response `ok` to `message`, `message_formatted`, `reply`, `react` and `redact` means that
  the bot accepted the send. It does not mean that the send reached the room. While 64 sends
  wait for the homeserver, the response is the failure `busy`, and the plugin can try again.
- `hera-proto`: the DaZeus-style `[ascii-size]{json}` framing codec. Kani proves that the codec
  never panics and that a frame survives a round trip
  ([verification](docs/verification.md)).
- `hera-proto`: the wire types `Request`, `Response` and `Event`.
- `hera-core`: the pure router `decide`. A plugin must send `hello` with the shared token as its
  first frame, or the router closes the connection.
- `hera-core`: the requests `subscribe`, `unsubscribe` and `command`.
- `hera-core`: the events `MESSAGE`, `COMMAND`, `REACTION`, `REDACTION`, `CONNECT` and
  `DISCONNECT`. A command that is `admin_only` reaches a plugin only if an admin sent it.
- `hera-core`: the outbound requests `message`, `message_formatted`, `reply`, `react` and
  `redact`.
- `hera-core`: the queries `rooms`, `is_admin`, `members` and `config`.
- `hera-core`: the request `property` with `get`, `set`, `delete` and `keys`. The router puts
  each key under `<plugin_id>.`, so a plugin reaches only its own keys. A key must not be empty.
  A string value is stored as it is, and any other JSON value as its JSON text.
- `hera-core`: the property store, with a SQLite implementation and an in-memory one for tests.
  Listing keys by prefix compares byte for byte: `_`, `%` and
  letter case have no special meaning.
- `hera-core`: the plugin socket server. It accepts TCP connections and reads frames.
  A connection ends when the peer sends bytes that are not a frame with a request,
  when the size of a frame has more than 7 digits, when the plugin does not take a frame
  within 10 seconds, or when 256 frames wait for the plugin. A close by the core drops the frames
  that still wait.

- `hera-core`: the Matrix transport, on `matrix-sdk` with end-to-end encryption.
  The bot has no password: it uses a user id, a device id and an access token that the
  operator gets with one manual login, and a passphrase for its store. It ignores its own
  events, events whose time stamp differs more than 120 seconds from the clock, edits, and
  messages that are not plain text (`m.text`). So it does not answer old commands after a long
  stop ([design](docs/designs/matrix-transport.md)).

### Changed

- The core has a new crate, `hera-conn`, with the steps on the map of plugin connections. Verus
  proves them. The build of the core now needs the crate `vstd` and five more crates of the
  Verus project. Nothing changes for a plugin.
- The plugin socket turns on TCP keepalive for each plugin connection. When the machine or the
  network of a plugin fails, the core ends the connection after about one minute, and the
  plugin id is free again. A plugin needs to do nothing for this.
- The plugin socket has limits for a peer that has not made a request
  ([design](docs/designs/protocol-hardening.md)). A plugin must send its `hello` within
  10 seconds after it connects, and the `hello` frame can have a payload of at most 4096 bytes.
  The core keeps at most 64 plugin connections and drops one more when it arrives.
- `hera-proto`: `encode_frame` returns a `Result`. It refuses an empty text, a text that does
  not start with `{` and a text of more than 1 MiB, so it builds no frame that the decoder
  refuses. `encode_response` and `encode_event` return the new error type `EncodeError`
  ([design](docs/designs/protocol-hardening.md)).
- The framing refuses a size of more than 7 digits, also when the digits are zeros, and a size
  of 0 (the new `FrameError::Empty`). A peer that sends only digits is refused at the eighth.
- A response that would be larger than a frame is replaced by the error `response too large`,
  and an event that would be larger is not sent. Before, the core closed the connection.
- The router handles nothing of a connection after it asked to close it. Before, a correct
  `hello` that came in the same packet as a refused one got a success response
  ([design](docs/designs/protocol-hardening.md)).
- One connection for each plugin id. A `hello` with an id that another connection has is
  refused, and the core closes the new connection. The first connection stays.
- A second `hello` on a connection gets the error `already authenticated`, not `unknown request`.
- The list of rooms of the bot is an allow-list. A plugin gets no event of another room, and a
  request `message`, `message_formatted`, `reply`, `react`, `redact` or `members` for another
  room gets the error `room not allowed`. With an empty list the bot works in no room.
- An empty command prefix turns commands off. Before, each message was read as a command.
- `hello` refuses a plugin id that contains a dot. With a dot, plugin `a` could reach the keys
  of plugin `a.b`.

[Unreleased]: https://github.com/vetkat/hera-core/commits/main
