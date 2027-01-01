#!/usr/bin/env bash
# Tests of tools/check-version.sh. Each test calls a pure function with text and compares the
# printed result. Run: bash tools/tests/test-check-version.sh
set -u
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=tools/check-version.sh
. "$here/../check-version.sh"

failed=0
check() { # name, expected, actual
  if [ "$2" = "$3" ]; then
    echo "ok   $1"
  else
    echo "FAIL $1"
    echo "  expected: $2"
    echo "  actual:   $3"
    failed=1
  fi
}

cargo_toml='[workspace]
members = ["crates/a"]

[workspace.package]
edition = "2021"
version = "0.3.1"

[workspace.dependencies]
serde = { version = "1" }'

unreleased_log='# Changelog

## [Unreleased]

### Added

- A new request.

## [0.3.0] - 2026-12-01

### Fixed

- A bug.

[Unreleased]: https://example.org/compare/v0.3.0...HEAD'

released_log='# Changelog

## [Unreleased]

## [0.3.1] - 2026-12-29

### Fixed

- A bug.
- Another bug.

## [0.3.0] - 2026-12-01

### Added

- The first feature.

[0.3.1]: https://example.org/compare/v0.3.0...v0.3.1'

# --- workspace_version
check "the version comes from [workspace.package], not from a dependency" \
  "0.3.1" "$(workspace_version "$cargo_toml")"
check "no version gives nothing" \
  "" "$(workspace_version '[workspace]
members = []')"

# --- is_semver
check "X.Y.Z is a version" "yes" "$(is_semver 1.20.3 && echo yes || echo no)"
check "a v prefix is not a version" "no" "$(is_semver v1.2.3 && echo yes || echo no)"
check "two parts are not a version" "no" "$(is_semver 1.2 && echo yes || echo no)"
check "a suffix is not a version" "no" "$(is_semver 1.2.3-rc1 && echo yes || echo no)"

# --- sections
check "the sections come in file order, with their dates" \
  "Unreleased|
0.3.1|2026-12-29
0.3.0|2026-12-01" "$(sections "$released_log")"

# --- section_body
check "the body of a section stops at the next section" \
  "### Fixed

- A bug.
- Another bug." "$(section_body "$released_log" 0.3.1)"
check "the body of the last section stops at the link list" \
  "### Added

- The first feature." "$(section_body "$released_log" 0.3.0)"
check "an empty Unreleased has an empty body" "" "$(section_body "$released_log" Unreleased)"
check "an unknown section has an empty body" "" "$(section_body "$released_log" 9.9.9)"

# --- problems, without a tag
check "Unreleased on top is fine" "" "$(problems 0.3.1 "$unreleased_log" "")"
check "an empty Unreleased above the version is fine" "" "$(problems 0.3.1 "$released_log" "")"
check "a version that is not X.Y.Z is a problem" \
  "the workspace version '0.3' does not have the form X.Y.Z" \
  "$(problems 0.3 "$unreleased_log" "")"
check "a changelog without Unreleased on top is a problem" \
  "the first section of CHANGELOG.md must be Unreleased, not 0.3.1" \
  "$(problems 0.3.1 "## [0.3.1] - 2026-12-29" "")"
check "a changelog with no section is a problem" \
  "CHANGELOG.md has no section" "$(problems 0.3.1 "# Changelog" "")"
check "a released version newer than the workspace version is a problem" \
  "CHANGELOG.md documents 0.3.1, but the workspace version is 0.3.0" \
  "$(problems 0.3.0 "$released_log" "")"

# --- problems, with a tag
check "a tag that matches a dated section with an empty Unreleased is fine" \
  "" "$(problems 0.3.1 "$released_log" v0.3.1)"
check "a tag that does not name the version is a problem" \
  "the tag v0.4.0 does not name the workspace version 0.3.1" \
  "$(problems 0.3.1 "$released_log" v0.4.0)"
check "a release with entries left in Unreleased is a problem" \
  "the newest released section of CHANGELOG.md must be 0.3.1, not 0.3.0
Unreleased in CHANGELOG.md still has entries" \
  "$(problems 0.3.1 "$unreleased_log" v0.3.1)"
check "a released section without a date is a problem" \
  "the section 0.3.1 of CHANGELOG.md has no date" \
  "$(problems 0.3.1 "## [Unreleased]

## [0.3.1]

- A fix." v0.3.1)"

# --- crate_problems
check "a crate that inherits the version is fine" \
  "" "$(crate_problems crates/a/Cargo.toml '[package]
name = "a"
version.workspace = true')"
check "a crate with its own version is a problem" \
  "crates/a/Cargo.toml must say version.workspace = true" \
  "$(crate_problems crates/a/Cargo.toml '[package]
name = "a"
version = "0.1.0"')"

# --- notes
check "notes prints the body of the section" \
  "### Added

- A new request." \
  "$(notes "$unreleased_log" Unreleased)"
check "notes succeeds for a section with a body" \
  "0" "$(notes "$unreleased_log" Unreleased >/dev/null 2>&1; echo $?)"
check "notes fails for a section that does not exist" \
  "1" "$(notes "$unreleased_log" 9.9.9 >/dev/null 2>&1; echo $?)"
check "notes says which section is missing, on stderr" \
  "version check: CHANGELOG.md has no notes for 9.9.9" \
  "$(notes "$unreleased_log" 9.9.9 2>&1 >/dev/null)"
check "notes fails for a section with no body" \
  "1" "$(notes "## [Unreleased]

## [0.3.1] - 2026-12-02

## [0.3.0] - 2026-12-01

- A fix." 0.3.1 >/dev/null 2>&1; echo $?)"

exit "$failed"
