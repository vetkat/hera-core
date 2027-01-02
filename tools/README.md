# tools

## Overview

Two bash scripts that the CI workflows run as checks, and the Python tools of the text check. `check-version.sh` checks that the version in
the root `Cargo.toml` agrees with `CHANGELOG.md`, with the crate manifests and, on a release, with
the tag. `pr-check.sh` checks the title of a pull request and its changelog entry. In both scripts
the functions take text and print text, and only `main` reads files. `main` runs only when a
shell executes the script, so a test can source the script and call one function. The rules behind the
checks are in [docs/versioning.md](../docs/versioning.md).

`text_check.py` checks the prose in the Markdown files and in the Rust comments. `prose.py` finds
that prose. `review_stamp.py` stops a commit from Claude Code until the skill `ste80-humanizer`
ran on the staged files. The git hook `.githooks/pre-commit` runs the stamp check and the text
check. `vendor/ste_check.py` is the checker of the skill, unchanged.
[THIRD_PARTY.md](../THIRD_PARTY.md) names its source and licence.

`e2e.py` is the test with a homeserver. It starts a throwaway Synapse container, the image of the
core and the image of the ping plugin. Then it checks that `!ping` gives `pong`, that a property
is still there after a new start of the core, and that the bot keeps one device. Run it with
`python3 -m tools.e2e <image of the core> <image of the ping plugin>`. It needs `docker`.

Its
pure functions have tests in `tests/test_e2e.py`. The constant `SYNAPSE_IMAGE` pins the Synapse
version. [The design](../docs/designs/deployment.md) says what the test proves.

## Interface

`check-version.sh`

- `tools/check-version.sh`: the check for a normal commit. It prints
  `version check: <version> is consistent` and exits 0, or it prints one line per problem on
  stderr and exits 1.
- `tools/check-version.sh <tag>`: the same check with the rules for a release tag, for example
  `v0.1.0`. Every first argument other than `notes` is read as a tag.
- `tools/check-version.sh notes [version]`: prints the body of the changelog section of that
  version. Without a version it uses the workspace version. The changelog can have no section
  for the version, or an empty one. Then the script prints one line on stderr and exits 1. So
  the release workflow stops before it makes a release with empty notes.
- Functions: `workspace_version <Cargo.toml text>`, `is_semver <string>`,
  `sections <changelog text>`, `section_body <changelog text> <section name>`,
  `notes <changelog text> <version>`,
  `crate_problems <path> <manifest text>`, `problems <version> <changelog text> <tag>`, `main`.

`pr-check.sh`

- `tools/pr-check.sh "<title>" "<changed files, one per line>" "<labels, separated by spaces>"`:
  prints `pr check: the title and the changelog are fine` and exits 0, or it prints one line per
  problem on stderr and exits 1.
- Functions: `title_problems <title>`, `changelog_problems <changed files> <labels>`, `main`.

`text_check.py`

- `python3 -m tools.text_check`: checks every tracked `.md` and `.rs` file. It prints one line
  for each finding, `<path>:<line>: <rule>: <message> (<excerpt>)`, and exits 1 when a finding is
  left. With no finding it exits 0.
- `python3 -m tools.text_check FILE ...`: checks only these files.
- `.ste-allow` in the repository root lists the accepted findings. One entry is one line:
  `rule | file pattern | word | reason`. The word is optional. An entry without a word accepts
  each finding of that rule in those files.
- Functions: `kind <path>`, `prose_of <path> <text>`, `check_files <texts>`, `parse_allow <text>`,
  `allowed <finding> <allows>`, `main`.

`prose.py`

- `markdown_prose <text>`: the text without code blocks, code spans, link targets and URLs.
- `rust_prose <text>`: the text of the comments. It leaves out code, strings, code blocks in doc
  comments, code spans and URLs.
- `without_link_definitions <text>`: the Markdown without its link definitions.

`review_stamp.py`

- `python3 -m tools.review_stamp stamp`: saves the hash of the staged tree in the git folder.
- `python3 -m tools.review_stamp check`: the check of the git hook. With `CLAUDECODE` in the
  environment it exits 1 unless the stamp is the hash of the tree that git is about to commit.
  Without `CLAUDECODE` it exits 0.
- `python3 -m tools.review_stamp`: reads the JSON of a Claude Code PreToolUse hook on stdin. It
  exits 2 for a `git commit` while `core.hooksPath` is not `.githooks`, and for a commit with
  `--no-verify` or `-n`. This repository does not turn that hook on.

Subdirectory `tests/` holds the tests of all the tools. It has no contract file of its own.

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
  does not read the TOML table that holds the line.

`pr-check.sh`

- A title matches
  `^(feat|fix|docs|ci|chore|build|test|refactor|perf|style|revert)(\([a-z0-9/_-]+\))?!?: [^ ].*`.
- If a changed path starts with `crates/`, the changed files include `CHANGELOG.md` or the labels
  include `no-changelog`. The check sees only that the file changed. It does not see a new entry.

`text_check.py` and `prose.py`

- Each line of the output of `markdown_prose` and `rust_prose` belongs to the same line of the
  input. So a finding has the line number of the source.
- The check does not read files under `tools/vendor/`, and it reads no file type but `.md` and
  `.rs`.
- An entry in `.ste-allow` has a rule, a path and a reason. The rule cannot be `*`.
- The check is a heuristic. It finds places to read again. It does not prove that a text is
  good.

`review_stamp.py`

- The stamp belongs to one tree. A change to the staged files after the stamp makes it old.
- A commit by a person needs no stamp.

## Side Effects

- `check-version.sh` reads `Cargo.toml` and `CHANGELOG.md` in the repository root in every mode,
  and each `crates/*/Cargo.toml` in the check modes. It finds the root from its own location, so
  the working directory of the caller does not matter.
- `pr-check.sh` reads no files. Its three arguments are its only input. The workflow gets the list
  of changed files with `gh pr diff` before it calls the script.
- Neither script writes a file or uses the network. Both write only to stdout and stderr.
- `text_check.py` runs `git ls-files` and reads the tracked `.md` and `.rs` files and
  `.ste-allow`. It writes no file.
- `review_stamp.py stamp` runs `git write-tree` and writes the file `review-stamp` in the git
  folder of the worktree. The other modes read that file or the git configuration.
- A shell that sources a script runs `set -u` and gets the functions of the script. Both scripts
  define `main`, so a shell that sources both keeps only the second `main`.

## Verification

- Run: `bash tools/tests/test-check-version.sh`
- Run: `bash tools/tests/test-pr-check.sh`
- Run: `python3 -m tools.tests`. It needs no package. `python3 -m pytest tools/tests` runs the
  same tests.
