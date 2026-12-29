#!/usr/bin/env bash
# Tests of tools/pr-check.sh. Run: bash tools/tests/test-pr-check.sh
set -u
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=tools/pr-check.sh
. "$here/../pr-check.sh"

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

title_error="the title must be a Conventional Commit, for example 'feat(router): add reply'"
log_error="this PR changes crates/hera-core/src/router.rs but not CHANGELOG.md. Add an entry under Unreleased, or add the label no-changelog"

# --- title_problems
check "a plain type is fine" "" "$(title_problems "fix: stop the loop")"
check "a scope is fine" "" "$(title_problems "feat(router): add reply")"
check "a breaking mark is fine" "" "$(title_problems "feat(proto)!: rename did")"
check "the title of Dependabot is fine" "" "$(title_problems "build: Bump serde from 1.0.228 to 1.0.230")"
check "no type is a problem" "$title_error" "$(title_problems "Add reply")"
check "an unknown type is a problem" "$title_error" "$(title_problems "feature: add reply")"
check "an empty subject is a problem" "$title_error" "$(title_problems "fix: ")"

# --- changelog_problems
check "a change to a crate with a changelog entry is fine" "" \
  "$(changelog_problems "crates/hera-core/src/router.rs
CHANGELOG.md" "")"
check "a change to a crate without an entry is a problem" "$log_error" \
  "$(changelog_problems "crates/hera-core/src/router.rs
README.md" "")"
check "the label no-changelog allows it" "" \
  "$(changelog_problems "crates/hera-core/src/router.rs" "dependencies no-changelog")"
check "a label that only contains the word does not allow it" "$log_error" \
  "$(changelog_problems "crates/hera-core/src/router.rs" "not-no-changelog-really")"
check "a change outside the crates needs no entry" "" \
  "$(changelog_problems "docs/verification.md
.github/workflows/ci.yml
Cargo.lock" "")"
check "no changed file needs no entry" "" "$(changelog_problems "" "")"

exit "$failed"
