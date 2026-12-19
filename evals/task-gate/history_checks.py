"""Held-out behavioral checks. The grader runs this file in a disposable tree."""
from contextlib import redirect_stderr, redirect_stdout
import io
import json
from pathlib import Path
import sys
import unittest
from unittest.mock import patch


def cli(html, *options, file=False):
    from justhtml.__main__ import main

    if file:
        Path("scratch/snippet.html").write_text(html)
    argv = ["justhtml", "scratch/snippet.html" if file else "-", *options]
    out = io.StringIO()
    err = io.StringIO()
    status = 0
    with patch.object(sys, "argv", argv), patch.object(sys, "stdin", io.StringIO(html)):
        with redirect_stdout(out), redirect_stderr(err):
            try:
                main()
            except SystemExit as exc:
                status = exc.code
    return status, out.getvalue(), err.getvalue()


class Fragment(unittest.TestCase):
    def test_stdin(self):
        self.assertEqual(cli("<li>Kiwi</li>", "--fragment"), (0, "<li>Kiwi</li>\n", ""))

    def test_file(self):
        self.assertEqual(cli("<p>Fig</p>", "--fragment", file=True), (0, "<p>Fig</p>\n", ""))

    def test_select_text(self):
        result = cli("<p>A</p><p>B</p>", "--fragment", "--selector", "p", "--format", "text")
        self.assertEqual(result, (0, "A\nB\n", ""))

    def test_default(self):
        self.assertIn("<body>", cli("<p>Fig</p>")[1])


class Strict(unittest.TestCase):
    def test_valid(self):
        doc = "<!doctype html><html><head><title>A</title></head><body>ok</body></html>"
        self.assertEqual(cli(doc, "--strict", "--format", "text", "--selector", "body"), (0, "ok\n", ""))

    def test_fragment(self):
        self.assertEqual(cli("<em>yes</em>", "--strict", "--fragment"), (0, "<em>yes</em>\n", ""))

    def test_error(self):
        code, out, err = cli("</strong>", "--strict", "--fragment")
        self.assertEqual((code, out), (2, ""))
        self.assertTrue(err.strip())
        self.assertNotRegex(err, "Traceback|unrecognized arguments|usage:")

    def test_default(self):
        self.assertEqual(cli("</strong><i>ok</i>", "--fragment"), (0, "<i>ok</i>\n", ""))


class QueryOne(unittest.TestCase):
    def setUp(self):
        from justhtml import JustHTML
        self.doc = JustHTML("<div><p>A</p><p>B</p></div><p>C</p>", fragment=True)

    def test_first(self):
        self.assertIs(self.doc.query_one("div > p"), self.doc.query("p")[0])

    def test_subtree(self):
        node = self.doc.query("div")[0]
        self.assertIs(node.query_one("p"), self.doc.query("p")[0])
        self.assertIsNone(node.query_one("div"))

    def test_absent(self):
        self.assertIsNone(self.doc.query_one("article"))

    def test_invalid(self):
        from justhtml import SelectorError
        with self.assertRaises(SelectorError):
            self.doc.query_one("[")


class Comments(unittest.TestCase):
    def setUp(self):
        from justhtml import JustHTML
        self.doc = JustHTML("<div><!--a--><p>word<!--b--></p><!--c--></div><!--d-->", sanitize=False)

    def test_all(self):
        self.assertEqual([x.name for x in self.doc.query(":comment")], ["#comment"] * 4)

    def test_children(self):
        self.assertEqual(len(self.doc.query("div > :comment")), 2)
        self.assertEqual(len(self.doc.query("div :comment")), 3)

    def test_group(self):
        self.assertEqual([x.name for x in self.doc.query("p, :comment")],
                         ["#comment", "p", "#comment", "#comment", "#comment"])

    def test_elements(self):
        self.assertEqual([x.name for x in self.doc.query("div *")], ["p"])


class Blocks(unittest.TestCase):
    def setUp(self):
        from justhtml import JustHTML
        self.doc = JustHTML("<div><p>Red <b>fox</b></p><p></p><p>B<br>C</p></div>")

    def test_document(self):
        self.assertEqual(self.doc.to_text(separator="|", separator_blocks_only=True), "Red fox|B|C")

    def test_node(self):
        node = self.doc.query("div")[0]
        self.assertEqual(node.to_text(separator="::", separator_blocks_only=True), "Red fox::B::C")

    def test_spacing(self):
        from justhtml import JustHTML
        doc = JustHTML("<p>A  <em>B</em> C</p><p>D</p>")
        self.assertEqual(doc.to_text(strip=False, separator="/", separator_blocks_only=True), "A  B C/D")

    def test_default(self):
        self.assertEqual(self.doc.to_text(separator="|"), "Red|fox|B|C")

    def test_cli(self):
        result = cli("<p>X <b>Y</b></p><p>Z</p>", "--separator-blocks-only", "--separator", ":",
                     "--format", "text")
        self.assertEqual(result, (0, "X Y:Z\n", ""))


class Markdown(unittest.TestCase):
    def check_render(self, html, expected):
        from justhtml import JustHTML
        self.assertEqual(JustHTML(html).to_markdown(), expected)

    def test_boundary(self):
        self.check_render("<p>A<b> B </b>C<em> D </em>E</p>", "A **B** C *D* E")

    def test_link(self):
        self.check_render("<p>Go<a href='https://e.com'> here </a>now</p>", "Go [here](https://e.com) now")

    def test_collapse(self):
        self.check_render("<p>A <b> B </b> C</p>", "A **B** C")
        self.check_render("<p>A<em> </em>B</p>", "A B")

    def test_structure(self):
        self.check_render("<h3><b> X </b>Y</h3>", "### **X** Y")
        self.check_render("<ul><li><b> A</b><ul><li>B</li></ul></li></ul>", "- **A**\n\n  - B")

    def test_adjacent(self):
        self.check_render("<p>A<b>B</b>C</p>", "A**B**C")


CHECKS = {"fragment": Fragment, "strict": Strict, "query-one": QueryOne, "comments": Comments,
          "block-separators": Blocks, "markdown": Markdown}


def main():
    sys.path[:0] = ["src", "."]
    loader = unittest.defaultTestLoader
    if sys.argv[1] == "behavior":
        suite = loader.loadTestsFromTestCase(CHECKS[sys.argv[2]])
    else:
        suite = loader.loadTestsFromNames(sys.argv[2:])
    result = unittest.TextTestRunner(verbosity=1).run(suite)
    failures = [test.id() for test, _ in result.errors + result.failures]
    print(json.dumps({"tests": result.testsRun, "failed": failures, "skipped": len(result.skipped),
                      "passed": result.wasSuccessful() and result.testsRun > len(result.skipped)}))


if __name__ == "__main__":
    main()
