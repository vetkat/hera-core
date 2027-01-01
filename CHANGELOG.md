# Changelog

All notable changes to Hera are in this file. The format follows
[Keep a Changelog 1.0.0](https://keepachangelog.com/en/1.0.0/), and the project uses
[semantic versioning](https://semver.org/spec/v2.0.0.html). The version rules for this project
are in [docs/versioning.md](docs/versioning.md).

An entry describes a change that a plugin author or an operator of the bot can see.

## [Unreleased]

### Added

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
  Plugin requests do not reach it yet. Listing keys by prefix compares byte for byte: `_`, `%` and
  letter case have no special meaning.
- `hera-core`: the plugin socket server. It accepts TCP connections and reads frames; nothing
  starts it yet. A connection ends when the peer sends bytes that are not a frame with a request,
  when more than 32 bytes come before the `{` of a frame, when the plugin does not take a frame
  within 10 seconds, or when 256 frames wait for the plugin. A close by the core drops the frames
  that still wait.

### Changed

- The router handles nothing of a connection after it asked to close it. Before, a correct
  `hello` that came in the same packet as a refused one got a success response
  ([design](docs/designs/protocol-hardening.md)).
- One connection for each plugin id. When a plugin sends a correct `hello` with an id that
  another connection has, the core closes that other connection.
- A second `hello` on a connection gets the error `already authenticated`, not `unknown request`.
- The list of rooms of the bot is an allow-list. A plugin gets no event of another room, and a
  request `message`, `message_formatted`, `reply`, `react`, `redact` or `members` for another
  room gets the error `room not allowed`. With an empty list the bot works in no room.
- An empty command prefix turns commands off. Before, each message was read as a command.
- `hello` refuses a plugin id that contains a dot. With a dot, plugin `a` could reach the keys
  of plugin `a.b`.

[Unreleased]: https://github.com/vetkat/hera-core/commits/main
