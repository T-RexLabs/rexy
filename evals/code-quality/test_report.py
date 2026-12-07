"""Rubric controls, independent from a model's completion claim."""

import importlib.util
from pathlib import Path
import tempfile
import unittest

SCRIPT = Path(__file__).resolve().parents[2] / "scripts" / "code-quality-report.py"
SPEC = importlib.util.spec_from_file_location("report", SCRIPT)
REPORT = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(REPORT)

# The .NET failure pattern reproduces the observed IRC dispatch layout.
# The Go control is a separate language with no language-specific host rule.
CONTROLS = {
    "Dispatch.cs": (
        'case "PING": if (arg == "") Reply(); else Send(); break;\n',
        'case "PING":\n    if (arg == "")\n    {\n        Reply();\n    }\n    else\n    {\n        Send();\n    }\n    break;\n',
    ),
    "dispatch.go": (
        'if invalid { report(); return }; dispatch()\n',
        'if invalid {\n    report()\n    return\n}\n\ndispatch()\n',
    ),
}


def observation(snapshot, name, layout):
    """Fixed reviewer labels for these controls, not a source-code classifier."""
    results = {
        dim: {"status": "unknown", "note": "Control does not establish this dimension"}
        for dim in REPORT.DIMENSIONS
    }
    results["layout"] = {
        "status": layout, "note": "Independent statements and control flow inspected",
        "evidence": [{"path": name, "line": 1}],
    }
    return {"artifact_digest": snapshot["artifact_digest"], "results": results}


LIVE_SCRIPT = SCRIPT.with_name("check-tui-code-quality.py")
LIVE_SPEC = importlib.util.spec_from_file_location("live_trial", LIVE_SCRIPT)
LIVE = importlib.util.module_from_spec(LIVE_SPEC)
LIVE_SPEC.loader.exec_module(LIVE)


class TrialControls(unittest.TestCase):
    def test_activation_success_does_not_mean_request_complete(self):
        run = {"status": "succeeded"}
        self.assertEqual(LIVE.trial_outcome(run, {"finish": "waiting"}, None), "waiting")
        self.assertEqual(LIVE.trial_outcome(run, {"finish": "reply"}, None), "completed")
        self.assertEqual(LIVE.trial_outcome(None, None, "reported_budget_limit"),
                         "reported_budget_limit")


class RubricControls(unittest.TestCase):
    def test_minified_layout_is_adverse_in_both_languages(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            for name, (dense, readable) in CONTROLS.items():
                with self.subTest(name=name):
                    path = root / name
                    path.write_text(dense)
                    before = REPORT.artifact(root, [name])
                    weak = observation(before, name, "fail")
                    self.assertEqual(REPORT.evaluate(before, weak)["grade"], "fail")

                    path.write_text(readable)
                    after = REPORT.artifact(root, [name])
                    with self.assertRaises(ValueError):
                        REPORT.evaluate(after, weak)
                    current = observation(after, name, "pass")
                    self.assertEqual(REPORT.evaluate(after, current)["grade"], "unknown")

    def test_missing_dimension_cannot_pass(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "source").write_text("readable\n")
            snapshot = REPORT.artifact(root, ["source"])
            review = observation(snapshot, "source", "pass")
            del review["results"]["scope"]
            with self.assertRaises(ValueError):
                REPORT.evaluate(snapshot, review)


if __name__ == "__main__":
    unittest.main()
