from tools import prose


def lines(text):
    return text.split("\n")


def test_markdown_keeps_the_line_count():
    text = "a\n```\ncode\n```\nb\n"
    assert len(lines(prose.markdown_prose(text))) == len(lines(text))


def test_markdown_drops_code_blocks_and_spans():
    out = prose.markdown_prose("The `color` key.\n```lua\nlocal color = 1\n```\n")
    assert "color" not in out
    assert "The" in out and "key." in out


def test_markdown_drops_tilde_fences():
    assert "color" not in prose.markdown_prose("~~~\ncolor\n~~~\n")


def test_markdown_drops_link_targets_and_urls():
    out = prose.markdown_prose(
        "See [the docs](https://example.com/colour) and <https://x.org>.\n")
    assert "example" not in out and "x.org" not in out
    assert "the docs" in out


def test_rust_keeps_comments_only():
    out = prose.rust_prose('let color = 1; // the colour of the room\n'
                           'print("// not a comment");\n')
    assert lines(out) == ["the colour of the room", "", ""]


def test_rust_doc_comment_markers_are_dropped():
    assert prose.rust_prose("/// A doc comment.\n//! A crate comment.\n") == \
        "A doc comment.\nA crate comment.\n"


def test_rust_block_comments_span_lines():
    out = prose.rust_prose("/* first line\n * second line */ let x = 1;\n")
    assert lines(out)[:2] == ["first line", "second line"]


def test_rust_strings_over_lines_and_raw_strings_are_not_prose():
    out = prose.rust_prose('let s = "one // two\nthree // four";\n'
                           'let r = r#"a " // b"#; // real\n')
    assert lines(out) == ["", "", "real", ""]


def test_rust_an_escaped_quote_does_not_end_a_string():
    assert prose.rust_prose('let s = "a \\" // b"; // real\n') == "real\n"


def test_rust_chars_and_lifetimes_do_not_open_a_string():
    out = prose.rust_prose("let q = '\"'; // one\n"
                           "fn f<'a>(x: &'a str) {} // two\n"
                           "let e = '\\''; // three\n")
    assert lines(out) == ["one", "two", "three", ""]


def test_rust_code_blocks_in_doc_comments_are_not_prose():
    text = "/// Use it:\n/// ```\n/// let color = utilize();\n/// ```\n/// The end.\n"
    assert lines(prose.rust_prose(text)) == ["Use it:", "", "", "", "The end.", ""]


def test_rust_a_code_block_ends_with_its_comment():
    text = "/// ```\n/// let a = 1;\nfn f() {}\n// plain words\n"
    assert lines(prose.rust_prose(text))[3] == "plain words"


def test_rust_comment_code_spans_and_urls_are_not_prose():
    out = prose.rust_prose("// the `color` field, see https://example.com/colour here\n")
    assert "color" not in out and "example" not in out and "field" in out


def test_markdown_drops_link_definitions():
    text = "See [it][a].\n\n[a]: docs/design.md#a-long-anchor\n  [b]: <https://x.org> \"Title\"\n"
    out = prose.markdown_prose(text)
    assert lines(out)[2:4] == ["", ""]
    assert prose.without_link_definitions(text).split("\n")[2:4] == ["", ""]


def test_markdown_drops_reference_labels():
    out = prose.markdown_prose("See [the design][color-section] and [it][].\n")
    assert "color" not in out and "the design" in out
