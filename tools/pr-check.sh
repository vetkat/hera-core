#!/usr/bin/env bash
# Check a pull request: its title, and its changelog entry.
#
#   tools/pr-check.sh "<title>" "<changed files, one per line>" "<labels, space-separated>"
#
# The functions take text and print problems. See docs/versioning.md.
set -u

# The title must be a Conventional Commit. The release notes and the history depend on it.
title_problems() { # title
  local types='feat|fix|docs|ci|chore|build|test|refactor|perf|style|revert'
  printf '%s' "$1" | grep -Eq "^($types)(\([a-z0-9/_-]+\))?!?: [^ ].*" \
    || echo "the title must be a Conventional Commit, for example 'feat(router): add reply'"
}

# A change to a crate needs an entry in CHANGELOG.md, unless the PR has the label no-changelog.
changelog_problems() { # changed files, labels
  local first
  first="$(printf '%s\n' "$1" | grep -E '^crates/' | head -n 1)"
  [ -n "$first" ] || return 0
  printf '%s\n' "$1" | grep -Fxq 'CHANGELOG.md' && return 0
  printf '%s\n' "$2" | tr ' ' '\n' | grep -Fxq 'no-changelog' && return 0
  echo "this PR changes $first but not CHANGELOG.md. Add an entry under Unreleased, or add the label no-changelog"
}

main() {
  local found
  found="$(
    title_problems "${1:-}"
    changelog_problems "${2:-}" "${3:-}"
  )"
  if [ -n "$found" ]; then
    printf '%s\n' "$found" | sed 's/^/pr check: /' >&2
    return 1
  fi
  echo "pr check: the title and the changelog are fine"
}

if [ "${BASH_SOURCE[0]}" = "$0" ]; then
  main "$@"
fi
