"""Check the prose in Markdown files and in Rust comments.

The rules: the findings of the vendored humanizer checker, and no en dash
(the checker only flags em dashes). .ste-allow lists accepted exceptions.
Each entry names a rule, a file pattern, an optional word and a reason:

    passive | docs/designs/*.md | is derived | a term of the protocol

    python3 -m tools.text_check            # every tracked file
    python3 -m tools.text_check FILE ...   # only these files
"""
from __future__ import annotations

import fnmatch
import pathlib
import subprocess
import sys
from typing import NamedTuple

from tools import prose
from tools.vendor import ste_check

ROOT = pathlib.Path(__file__).resolve().parents[1]
EN_DASH = "–"
# Copied code keeps its upstream text.
SKIP = ("tools/vendor/",)
EXTRACT = {
    "markdown": prose.markdown_prose,
    "rust": prose.rust_prose,
}


class Finding(NamedTuple):
    path: str
    line: int
    rule: str
    message: str
    excerpt: str


class Allow(NamedTuple):
    rule: str
    path: str  # an fnmatch pattern
    word: str  # empty: any finding of this rule in these files
    reason: str


def kind(path: str) -> str | None:
    if path.startswith(SKIP):
        return None
    if path.endswith(".md"):
        return "markdown"
    if path.endswith(".rs"):
        return "rust"
    return None


def prose_of(path: str, text: str) -> str:
    found = kind(path)
    return EXTRACT[found](text) if found else ""


def _style(path: str, text: str) -> list[Finding]:
    # The checker skips Markdown code itself, so it gets the Markdown without
    # its link definitions, which are not prose.
    if kind(path) == "markdown":
        source = prose.without_link_definitions(text)
    else:
        source = prose_of(path, text)
    return [Finding(path, f.line, f.rule, f.message, f.excerpt)
            for f in ste_check.check(source, False)]


def _dashes(path: str, prose_text: str) -> list[Finding]:
    return [Finding(path, no, "en-dash", "en dash: use 'to', a hyphen or a comma",
                    line.strip()[:100])
            for no, line in enumerate(prose_text.split("\n"), 1) if EN_DASH in line]


def check_files(texts: dict[str, str]) -> list[Finding]:
    found: list[Finding] = []
    for path in sorted(texts):
        if kind(path) is None:
            continue
        found += _style(path, texts[path]) + _dashes(path, prose_of(path, texts[path]))
    return found


def parse_allow(text: str) -> tuple[list[Allow], list[str]]:
    allows, problems = [], []
    for no, line in enumerate(text.splitlines(), 1):
        if not line.strip() or line.lstrip().startswith("#"):
            continue
        fields = [field.strip() for field in line.split("|")]
        if len(fields) != 4:
            problems.append(f".ste-allow line {no}: use 'rule | path | word | reason'")
            continue
        rule, path, word, reason = fields
        if not rule or rule == "*" or not path or not reason:
            problems.append(f".ste-allow line {no}: an entry needs a rule (not *), "
                            "a path and a reason")
            continue
        allows.append(Allow(rule, path, word, reason))
    return allows, problems


def allowed(finding: Finding, allows: list[Allow]) -> bool:
    return any(a.rule == finding.rule
               and fnmatch.fnmatchcase(finding.path, a.path)
               and (not a.word or a.word.lower() in finding.excerpt.lower())
               for a in allows)


def tracked(root: pathlib.Path) -> list[str]:
    result = subprocess.run(["git", "ls-files", "-z"], cwd=root,
                            capture_output=True, text=True, check=True)
    return [p for p in result.stdout.split("\0") if p and (root / p).is_file()]


def relative(path: str) -> str:
    return pathlib.Path(path).resolve().relative_to(ROOT).as_posix()


def main(argv: list[str]) -> int:
    paths = [relative(p) for p in argv[1:]] or tracked(ROOT)
    texts = {p: (ROOT / p).read_text(encoding="utf-8") for p in paths if kind(p)}
    allow_file = ROOT / ".ste-allow"
    allow_text = allow_file.read_text(encoding="utf-8") if allow_file.exists() else ""
    allows, problems = parse_allow(allow_text)
    left = sorted(f for f in check_files(texts) if not allowed(f, allows))
    for problem in problems:
        print(f"text check: {problem}", file=sys.stderr)
    for f in left:
        print(f"{f.path}:{f.line}: {f.rule}: {f.message} ({f.excerpt})")
    if left:
        print(f"text check: {len(left)} finding(s). Fix the text, or add an entry "
              "with a reason to .ste-allow.", file=sys.stderr)
    return 1 if left or problems else 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
