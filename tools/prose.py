"""Pull the prose out of Markdown files and Rust comments.

Each function returns text with the same number of lines as its input.
A line without prose becomes an empty line, so a finding in the output
has the line number of the source.
"""
from __future__ import annotations

import re

FENCE = re.compile(r"^\s*(`{3,}|~{3,})")
CODE_SPAN = re.compile(r"`[^`]*`")
# A link target, inline (](url)) or by reference (][label]).
LINK_TARGET = re.compile(r"\]\([^)]*\)|\]\[[^\]]*\]")
URL = re.compile(r"<https?://[^>]*>|https?://\S+")
RAW_STRING = re.compile(r"\bb?r(#*)\"")
# A character literal: one character or one escape between single quotes.
CHAR = re.compile(r"'(?:\\(?:x[0-9a-fA-F]{2}|u\{[0-9a-fA-F_]+\}|.)|[^\\'])'")
LINK_DEFINITION = re.compile(r"^ {0,3}\[[^\]]+\]:\s*\S")


def without_link_definitions(text: str) -> str:
    """Blank out Markdown link definitions ([label]: target), line by line."""
    return "\n".join("" if LINK_DEFINITION.match(line) else line
                     for line in text.split("\n"))


def markdown_prose(text: str) -> str:
    out = []
    fence = None
    for line in without_link_definitions(text).split("\n"):
        match = FENCE.match(line)
        if fence:
            if match and match.group(1).startswith(fence):
                fence = None
            out.append("")
        elif match:
            fence = match.group(1)[0] * 3
            out.append("")
        else:
            line = CODE_SPAN.sub(lambda m: " " * len(m.group()), line)
            line = LINK_TARGET.sub("]", line)
            out.append(URL.sub(" ", line))
    return "\n".join(out)


def _rust_line(line: str, state: str | None) -> tuple[str | None, str | None]:
    """One line of Rust: its comment text, and the open state after it.

    state is None in code, "*/" in a block comment, and the closing
    delimiter of a string that is still open. The comment text is None
    for a line without a comment.
    """
    parts = []
    i = 0
    while i < len(line):
        if state == "*/":
            j = line.find("*/", i)
            parts.append(line[i:] if j < 0 else line[i:j])
            if j < 0:
                break
            i, state = j + 2, None
        elif state == '"':
            while i < len(line) and line[i] != '"':
                i += 2 if line[i] == "\\" else 1
            if i >= len(line):
                break
            i, state = i + 1, None
        elif state:
            j = line.find(state, i)
            if j < 0:
                break
            i, state = j + len(state), None
        elif line.startswith("//", i):
            parts.append(line[i + 2:].lstrip("/!"))
            break
        elif line.startswith("/*", i):
            i, state = i + 2, "*/"
        elif RAW_STRING.match(line, i):
            match = RAW_STRING.match(line, i)
            i, state = match.end(), '"' + match.group(1)
        elif line[i] == '"':
            i, state = i + 1, '"'
        elif CHAR.match(line, i):
            i = CHAR.match(line, i).end()
        else:
            i += 1
    if not parts:
        return None, state
    # A leading star is the border of a block comment.
    return " ".join(part.strip().lstrip("*") for part in parts), state


def rust_prose(text: str) -> str:
    out = []
    state = None
    fence = None  # the fence of a code block that is open in a comment
    for line in text.split("\n"):
        comment, state = _rust_line(line, state)
        if comment is None:
            fence = None  # a code block ends with its comment
            out.append("")
            continue
        match = FENCE.match(comment)
        if fence:
            if match and match.group(1).startswith(fence):
                fence = None
            out.append("")
        elif match:
            fence = match.group(1)[0] * 3
            out.append("")
        else:
            # A code span in a comment names code, such as a field.
            comment = URL.sub(" ", CODE_SPAN.sub(" ", comment))
            out.append(" ".join(comment.split()))
    return "\n".join(out)
