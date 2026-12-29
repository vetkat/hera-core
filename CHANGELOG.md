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

[Unreleased]: https://github.com/vetkat/hera-core/commits/main
