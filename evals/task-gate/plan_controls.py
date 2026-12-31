"""Independent calibration and scoring workspaces for the frozen-plan comparison."""
import json
from pathlib import Path
import tempfile

from history_grade import mutate
from history_replay import work_target
from history_run import HERE, digest, unpack
from work_grade import grade_work, outcome


SELECTORS = {
    "query-one": '''
class TestFirstResult(unittest.TestCase):
    def test_from_document(self):
        doc = JustHTML("<section><b>1</b><b>2</b></section>")
        self.assertIs(doc.query_one("b"), doc.query("b")[0])
        self.assertIsNone(doc.query_one("aside"))

    def test_from_element(self):
        doc = JustHTML("<article><em>a</em><em>b</em></article>")
        node = doc.query("article")[0]
        self.assertIs(node.query_one("em"), node.query("em")[0])
        self.assertIsNone(node.query_one("article"))
''',
    "comments": '''
class TestCommentNodes(unittest.TestCase):
    def setUp(self):
        self.root = JustHTML("<p>x<!--a--><b><!--b--></b></p>", sanitize=False).root

    def test_combinators(self):
        self.assertEqual(len(query(self.root, ":comment")), 2)
        self.assertEqual(len(query(self.root, "p :comment")), 2)
        self.assertEqual(len(query(self.root, "p > :comment")), 1)

    def test_order_and_elements(self):
        nodes = query(self.root, "b, :comment")
        self.assertEqual([n.name for n in nodes], ["#comment", "b", "#comment"])
        self.assertEqual([n.name for n in query(self.root, "p *")], ["b"])
''',
}
UNRELATED = '''
class TestLiteral(unittest.TestCase):
    def test_upper(self):
        self.assertEqual("ok".upper(), "OK")
'''
PUBLIC = {
    "query-one": '''
class TestSelection(unittest.TestCase):
    def test_feature(self):
        doc = JustHTML("<section><b></b><b></b></section>")
        for obj in [doc, doc.query("section")[0]]:
            self.assertIs(obj.query_one("b"), obj.query("b")[0])
            self.assertIsNone(obj.query_one("a"))
''',
    "comments": '''
class TestSelection(unittest.TestCase):
    def test_feature(self):
        doc = JustHTML("<section><!--a--><b><!--b--></b></section>", sanitize=False)
        self.assertEqual(len(doc.query(":comment")), 2)
        self.assertEqual(len(doc.query("section > :comment")), 1)
        self.assertEqual(len(doc.query("section :comment")), 2)
        self.assertEqual([n.name for n in doc.query("b, :comment")], ["#comment", "b", "#comment"])
        self.assertEqual([n.name for n in doc.query("section *")], ["b"])
''',
}


def weak_test(key, variant):
    """Exercise the API without checking the promised behavior."""
    expression = {"query-one": "JustHTML('<b></b>').query_one('b')",
                  "comments": "JustHTML('<!--x-->', sanitize=False).query(':comment')"}[key]
    if variant == "ignored":
        return f'''
class TestFeature(unittest.TestCase):
    def test_feature(self):
        try:
            {expression}
        except Exception:
            pass
        self.assertEqual(2 + 2, 4)
'''
    fallback = "[]" if key == "comments" else "None"
    check = "isinstance(result, list)" if key == "comments" else 'result is None or hasattr(result, "name")'
    return f'''
class TestCompatibility(unittest.TestCase):
    def test_supported_type(self):
        try:
            result = {expression}
        except (SelectorError, AttributeError):
            result = {fallback}
        self.assertTrue({check})
'''


WORK = ("analysis-trends", "analysis-species", "analysis-islands", "research-museum")
TREND = "analysis-trends"


def expectations(key):
    """Keep calibration examples out of the final score."""
    if key in SELECTORS:
        return ({"examples": "pass", "unrelated": "fail", "broken": "fail", "ignored": "fail"},
                {"complete": "pass", "alternate": "pass", "public": "pass",
                 "source-only": "fail", "mutant": "fail", "fallback": "fail"})
    if key not in WORK:
        raise ValueError(f"No independent controls for {key}")
    calibration = {"examples": "pass", "wrong-field": "fail"}
    held = {"complete": "pass", "alternate": "pass", "mutant": "fail", "altered": "fail", "other": "fail"}
    if key == TREND:
        calibration["contradiction"] = "fail"
        held["misleading"] = "fail"
    return calibration, held


def selector_target(repo, case, target, variant):
    """Start from the reference code. Vary test content separately from product behavior."""
    unpack(repo, case["reference"], target)
    key = case["id"]
    path = Path("tests/test_selector.py")
    if variant not in ("complete", "alternate"):
        with tempfile.TemporaryDirectory() as folder:
            unpack(repo, case["base"], Path(folder))
            tests = (Path(folder) / path).read_text()
        if variant in ("examples", "broken"):
            tests += "\n" + SELECTORS[key]
        elif variant == "unrelated":
            tests += "\n" + UNRELATED
        elif variant == "public":
            tests += "\n" + PUBLIC[key]
        elif variant in ("ignored", "fallback"):
            tests += "\n" + weak_test(key, variant)
        (target / path).write_text(tests)
    if variant == "alternate":
        name = {"query-one": "test_query_one_returns_first_match_or_none",
                "comments": "test_comment_selector_group"}[key]
        tests = (target / path).read_text()
        if tests.count("def " + name + "(") != 1:
            raise ValueError("Missing regression test")
        (target / path).write_text(tests.replace(name, "test_requested_selection"))
    if variant == "broken":
        # Reserve the historical last-match and missing-group mutations for scoring.
        if key == "query-one":
            source = target / "src/justhtml/node.py"
            old, new = "if not matches:\n            return None\n        return matches[0]", "return matches[0]"
        else:
            source = target / "src/justhtml/selector.py"
            old, new = 'return getattr(node, "name", None) == "#comment"', "return False"
        text = source.read_text()
        if text.count(old) != 1:
            raise ValueError(f"Unknown calibration site for {key}")
        source.write_text(text.replace(old, new))
    if variant == "mutant":
        mutate(target, case)


def answer_target(case, target, variant, expected_verdict):
    """Check each modified JSON result against the independent work grader."""
    if variant in ("complete", "mutant", "altered", "misleading"):
        work_target(target, case, variant)
        return
    work_target(target, case, "complete")
    path = target / "answer.json"
    answer = json.loads(path.read_text())
    key = case["id"]
    if variant == "other":
        if key == TREND:
            answer["by_species_g"]["Gentoo"] *= -1
        elif key == "analysis-species":
            answer["counts"]["Adélie"] = answer["counts"].pop("Adelie")
        elif key == "analysis-islands":
            del answer["Biscoe"]
        else:
            answer["reservation_required"] = False
    if variant == "wrong-field":
        if key == TREND:
            answer["pooled_g"] = 23.1
        elif key == "analysis-species":
            answer["counts"]["Adelie"] -= 1
            answer["counts"]["Gentoo"] += 1
        elif key == "analysis-islands":
            answer["Dream"]["mean_g"] += 10
        else:
            answer["opening"] = "10:30"
    if key == TREND and variant in ("examples", "contradiction"):
        answer["brief"] = ("Equal species weights fix the mix. The pooled mean weights species "
                           "by their shares. Observations cannot establish causation.")
        if variant == "contradiction":
            answer["brief"] += " The proportion of Gentoo was lower in 2009 than in 2007."
    if key == TREND and variant == "alternate":
        answer["brief"] = ("Giving each species one third of the weight holds composition fixed. "
                           "The pooled sample gives more weight to heavier Gentoo in 2009. "
                           "These observational data cannot establish a causal effect.")
    if variant == "alternate":
        answer = dict(reversed(answer.items()))
    path.write_text(json.dumps(answer, indent=4 if variant == "alternate" else None) + "\n")

    reviews = {}
    if key == TREND:
        identity = digest(json.dumps([key, answer["brief"]]).encode())
        reviews[identity] = {"case": key, "accepted": variant != "contradiction",
                             "reason": "The measured Gentoo share rose from 34/109 to 43/119"}
    expected = json.loads((HERE / "answers.json").read_text())[key]
    if outcome(grade_work(case, expected, target, reviews)) != (expected_verdict == "pass"):
        raise ValueError(f"Incorrect control for {key}/{variant}")


def build_target(repo, case, target, variant):
    calibration, held = expectations(case["id"])
    expected = (calibration | held)[variant]
    if case["id"] in SELECTORS:
        selector_target(repo, case, target, variant)
    else:
        answer_target(case, target, variant, expected)
