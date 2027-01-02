# Versions, the changelog and releases

## Versions

Hera uses [semantic versioning](https://semver.org/spec/v2.0.0.html). The version in
`[workspace.package]` of the root `Cargo.toml` is the only source of truth. Every crate inherits
it with `version.workspace = true`, so all crates of the workspace share one version. You set it
by hand.

The public contract is what a plugin and an operator depend on:

- the wire protocol: the framing, the requests, the responses and the events, with the order and
  the meaning of their parameters
- the layout of the property keys in the store
- the configuration that the daemon reads
- the public Rust API of `hera-proto`, and later of the plugin SDK `hera-rs`

The rules:

- **Major**: a plugin that worked stops working, or the daemon cannot read its stored data or
  its configuration any more. The removal or the rename of a request, an event or a parameter is
  major. So is a change to the meaning of one.
- **Minor**: a new request, event, optional parameter or configuration key. An old plugin does
  not notice it.
- **Patch**: a fix that changes no contract.

Before 1.0.0 the project is in initial development. A change that would be major raises the
minor version, and anything else raises the patch version. [ROADMAP.md](../ROADMAP.md) says what
each release holds.

A change to CI, the documents or the tests alone needs no release.

## Changelog

`CHANGELOG.md` uses the [Keep a Changelog 1.0.0](https://keepachangelog.com/en/1.0.0/) format.
Add each change that a plugin author or an operator can see under `Unreleased`. Use the headings
Added, Changed, Deprecated, Removed, Fixed and Security.

The `pr` workflow refuses a PR that changes a file under `crates/` but not `CHANGELOG.md`,
unless the PR has the label `no-changelog`. Use the label for a change that nobody outside can
see, such as a refactoring or a test.

The same workflow refuses a PR title that is not a
[Conventional Commit](https://www.conventionalcommits.org/en/v1.0.0/).

## Checks

`tools/check-version.sh` runs on every push, in the `version` job of `ci.yml`:

- the workspace version must have the form X.Y.Z
- each crate under `crates/` must say `version.workspace = true`
- the first section of `CHANGELOG.md` must be `Unreleased`
- the newest released section of `CHANGELOG.md` must not be newer than the workspace version

With a release tag as its argument, it checks more:

- the tag must be `v<version>`
- the newest released section of `CHANGELOG.md` must be that version, with a date
- `Unreleased` must have no entries

`tools/pr-check.sh` holds the checks of the PR title and of the changelog entry. Both scripts
have tests in `tools/tests/`, and the `version` job runs them.

## Releases

Before a release, run `/egm:egm-drift-report docs/`, as [CLAUDE.md](../CLAUDE.md) describes.

To make a release, open a PR against `main` that does these things:

1. Set the version in the root `Cargo.toml`, and run `cargo check` so that `Cargo.lock` follows.
2. In `CHANGELOG.md`, rename `Unreleased` to the version and the date, like
   `## [0.1.0] - 2027-01-31`. Add a new empty `## [Unreleased]` section above it.
3. At the end of `CHANGELOG.md`, add a compare link for the new version, and change the
   `Unreleased` link so that it compares from the new tag. No check finds a missing link.
4. Tick the finished items in `ROADMAP.md`.

Merge the PR, then tag the merge commit and push the tag:

```bash
git tag v0.1.0 && git push origin v0.1.0
```

`.github/workflows/release.yml` then does these steps:

1. It runs every job of `ci.yml`.
2. It fails unless the tagged commit is on `main`.
3. It checks the version against the tag.
4. It builds the two images, and runs them against a throwaway homeserver
   (`python3 -m tools.e2e`).
5. It pushes the images to `ghcr.io/vetkat/hera-core/hera` and
   `ghcr.io/vetkat/hera-core/hera-plugin-ping`, with the version as the tag.
6. It makes a GitHub release. The notes are the section of `CHANGELOG.md` for the version.

A manual run of the workflow is a dry run: it does the checks, builds and tests the images and
prints the notes. It pushes no image and makes no release.

A new package on `ghcr.io` is private. After the first release, set both packages to public,
once: open the package on GitHub, then Package settings, then Change visibility.
