#!/usr/bin/env bash
# Check that the version is the same everywhere it appears.
#
# The version in [workspace.package] of Cargo.toml is the only source of truth. Each crate must
# inherit it. CHANGELOG.md must not document a newer version. For a release tag, the tag must name
# the version, and CHANGELOG.md must have a dated section for it and an empty Unreleased.
#
#   tools/check-version.sh                  every commit
#   tools/check-version.sh v0.1.0           a release tag
#   tools/check-version.sh notes [version]  print the release notes of a version; without the
#                                           argument, of the workspace version. It fails when
#                                           CHANGELOG.md has no section for it, or an empty one.
#
# The functions below take text and print text. Only main reads files. See docs/versioning.md.
set -u

# The version in [workspace.package] of the given Cargo.toml text.
workspace_version() {
  printf '%s\n' "$1" | awk '
    /^\[/ { in_package = ($0 == "[workspace.package]") }
    in_package && /^version[ \t]*=/ { gsub(/^[^"]*"|".*$/, ""); print; exit }'
}

# Succeeds if the argument has the form X.Y.Z.
is_semver() {
  printf '%s' "$1" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+$'
}

# The sections of the given changelog text, in file order. One line each: name|date.
sections() {
  printf '%s\n' "$1" | sed -nE 's/^## \[([^]]+)\]( - ([0-9]{4}-[0-9]{2}-[0-9]{2}))?[ \t]*$/\1|\3/p'
}

# The body of one section of the given changelog text, without blank lines around it.
section_body() {
  printf '%s\n' "$1" | awk -v want="## [$2]" '
    /^## \[/ { inside = (index($0, want) == 1); next }
    /^\[[^]]+\]: / { inside = 0 }
    inside { lines[++n] = $0 }
    END {
      first = 1; while (first <= n && lines[first] == "") first++
      while (n >= first && lines[n] == "") n--
      for (i = first; i <= n; i++) print lines[i]
    }'
}

# Prints the release notes of one version: the body of its section. Fails, with a message on
# stderr, when the changelog text has no section for the version or the section is empty.
notes() { # changelog text, version
  local body
  body="$(section_body "$1" "$2")"
  if [ -z "$body" ]; then
    echo "version check: CHANGELOG.md has no notes for $2" >&2
    return 1
  fi
  printf '%s\n' "$body"
}

# The problems of one crate manifest: it must inherit the workspace version.
crate_problems() { # path, text
  printf '%s\n' "$2" | grep -Eq '^version\.workspace[ \t]*=[ \t]*true' \
    || echo "$1 must say version.workspace = true"
}

# The problems of a version, a changelog text and a tag. The tag is empty for a normal commit.
problems() { # version, changelog text, tag
  local version="$1" log="$2" tag="$3" all first newest newest_date
  if ! is_semver "$version"; then
    # Nothing else can be compared with a version of the wrong form.
    echo "the workspace version '$version' does not have the form X.Y.Z"
    return
  fi
  all="$(sections "$log")"
  if [ -z "$all" ]; then
    echo "CHANGELOG.md has no section"
    return
  fi
  first="$(printf '%s\n' "$all" | head -n 1 | cut -d'|' -f1)"
  [ "$first" = "Unreleased" ] \
    || echo "the first section of CHANGELOG.md must be Unreleased, not $first"
  newest="$(printf '%s\n' "$all" | grep -v '^Unreleased|' | head -n 1 | cut -d'|' -f1)"
  newest_date="$(printf '%s\n' "$all" | grep -v '^Unreleased|' | head -n 1 | cut -d'|' -f2)"
  if [ -z "$tag" ]; then
    # The workspace version is the next release, or the release that was just made.
    if [ -n "$newest" ] && [ "$newest" != "$version" ] \
      && [ "$(printf '%s\n%s\n' "$newest" "$version" | sort -V | tail -n 1)" = "$newest" ]; then
      echo "CHANGELOG.md documents $newest, but the workspace version is $version"
    fi
    return
  fi
  [ "$tag" = "v$version" ] || echo "the tag $tag does not name the workspace version $version"
  if [ "$newest" != "$version" ]; then
    echo "the newest released section of CHANGELOG.md must be $version, not ${newest:-missing}"
  elif [ -z "$newest_date" ]; then
    echo "the section $version of CHANGELOG.md has no date"
  fi
  [ -z "$(section_body "$log" Unreleased)" ] || echo "Unreleased in CHANGELOG.md still has entries"
}

main() {
  local root version log found manifest
  root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
  version="$(workspace_version "$(cat "$root/Cargo.toml")")"
  log="$(cat "$root/CHANGELOG.md")"
  if [ "${1:-}" = "notes" ]; then
    notes "$log" "${2:-$version}"
    return
  fi
  found="$(
    problems "$version" "$log" "${1:-}"
    for manifest in "$root"/crates/*/Cargo.toml; do
      crate_problems "${manifest#"$root"/}" "$(cat "$manifest")"
    done
  )"
  if [ -n "$found" ]; then
    printf 'version check: %s\n' "$found" | sed '2,$s/^/version check: /' >&2
    return 1
  fi
  echo "version check: $version is consistent"
}

if [ "${BASH_SOURCE[0]}" = "$0" ]; then
  main "$@"
fi
