# tools

## Overview

Two bash scripts that the CI workflows run as checks. `check-version.sh` checks that the version in
the root `Cargo.toml` agrees with `CHANGELOG.md`, with the crate manifests and, on a release, with
the tag. `pr-check.sh` checks the title of a pull request and its changelog entry. In both scripts
the functions take text and print text, and only `main` reads files. `main` runs only when the
script is executed, so a test can source the script and call one function. The rules behind the
checks are in [docs/versioning.md](../docs/versioning.md).

## Interface

`check-version.sh`

- `tools/check-version.sh`: the check for a normal commit. It prints
  `version check: <version> is consistent` and exits 0, or it prints one line per problem on
  stderr and exits 1.
- `tools/check-version.sh <tag>`: the same check with the rules for a release tag, for example
  `v0.1.0`. Every first argument other than `notes` is read as a tag.
- `tools/check-version.sh notes [version]`: prints the body of the changelog section of that
  version. Without a version it uses the workspace version. When the changelog has no section
  for the version, or the section is empty, it prints one line on stderr and exits 1, so the
  release workflow stops before it makes a release with empty notes.
- Functions: `workspace_version <Cargo.toml text>`, `is_semver <string>`,
  `sections <changelog text>`, `section_body <changelog text> <section name>`,
  `notes <changelog text> <version>`,
  `crate_problems <path> <manifest text>`, `problems <version> <changelog text> <tag>`, `main`.

`pr-check.sh`

- `tools/pr-check.sh "<title>" "<changed files, one per line>" "<labels, separated by spaces>"`:
  prints `pr check: the title and the changelog are fine` and exits 0, or it prints one line per
  problem on stderr and exits 1.
- Functions: `title_problems <title>`, `changelog_problems <changed files> <labels>`, `main`.

Subdirectory `tests/` holds the test scripts for both. It has no contract file of its own.

## Invariants

`check-version.sh`

- The version in `[workspace.package]` of the root `Cargo.toml` is the only source of the version.
- The version has the form `X.Y.Z`, digits only. If it does not, the changelog and tag checks are
  skipped and the crate checks still run.
- The first section of `CHANGELOG.md` is `Unreleased`.
- Without a tag: the newest released section is not a higher version than the workspace version.
  A changelog with no released section passes.
- With a tag: the tag is `v<version>`, the newest released section is that version and has a date
  in the form `YYYY-MM-DD`, and the `Unreleased` section is empty.
- Each `crates/*/Cargo.toml` has a line that starts with `version.workspace = true`. The check
  does not look at the TOML table that holds the line.

`pr-check.sh`

- A title matches
  `^(feat|fix|docs|ci|chore|build|test|refactor|perf|style|revert)(\([a-z0-9/_-]+\))?!?: [^ ].*`.
- If a changed path starts with `crates/`, the changed files include `CHANGELOG.md` or the labels
  include `no-changelog`. The check sees only that the file changed. It does not see that an entry
  was added.

## Side Effects

- `check-version.sh` reads `Cargo.toml` and `CHANGELOG.md` in the repository root in every mode,
  and each `crates/*/Cargo.toml` in the check modes. It finds the root from its own location, so
  the working directory of the caller does not matter.
- `pr-check.sh` reads no files. Its three arguments are its only input. The workflow gets the list
  of changed files with `gh pr diff` before it calls the script.
- Neither script writes a file or uses the network. Both write only to stdout and stderr.
- Sourcing a script runs `set -u` in the calling shell and defines its functions. Both scripts
  define `main`, so a shell that sources both keeps only the second `main`.

## Verification

- Run: `bash tools/tests/test-check-version.sh`
- Run: `bash tools/tests/test-pr-check.sh`
