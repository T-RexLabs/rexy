"""Offline regression checks for the historical task benchmark."""
from collections import Counter
from copy import deepcopy
import json
from pathlib import Path
import sys
import tempfile
import time
import unittest
from unittest.mock import Mock, patch

import corpus_grade
import history_run
from history_grade import MUTATIONS, calibrated
from history_checks import CHECKS
from history_report import compare, corpus_outcome, corpus_summary, independent_grade, paired_replays, summarize
from history_run import CORPUS, HERE, SUITE, digest, gate, save, wait_for_result, work_digest


class HistoryTests(unittest.TestCase):
    def test_expanded_corpus_has_distinct_revisions_and_balanced_projects(self):
        manifest = json.loads(CORPUS.read_text())
        cases = manifest["cases"]
        self.assertEqual(len(cases), 30)
        self.assertEqual(len(manifest["projects"]), 5)
        for field in ("id", "base", "reference", "prompt"):
            self.assertEqual(len({case[field] for case in cases}), len(cases))
        self.assertEqual(set(corpus_grade.MUTATIONS), {case["id"] for case in cases})
        for project in manifest["projects"]:
            levels = Counter(case["difficulty"] for case in cases if case["project"] == project)
            self.assertEqual(levels, {"easy": 2, "medium": 2, "hard": 2})
        for case in cases:
            for field in ("base", "reference"):
                self.assertRegex(case[field], r"^[0-9a-f]{40}$")

    def test_calibration_report_does_not_count_controls_as_model_trials(self):
        cases = json.loads(CORPUS.read_text())["cases"]
        report = json.loads((HERE / "results/2026-12-19-corpus.json").read_text())
        self.assertEqual(report["suite"], digest(CORPUS.read_bytes()))
        self.assertEqual(set(report["controls"]), {case["id"] for case in cases})
        self.assertEqual(report["excluded"], [])
        self.assertEqual(report["trials"], [])
        expected = deepcopy(report)
        corpus_summary(expected, cases)
        self.assertEqual(report["calibration"], expected["calibration"])
        self.assertEqual(report["calibration"]["passed"], 30)
        self.assertEqual(report["calibration"]["snapshots"], 90)
        self.assertEqual(report["all"]["tasks"], 0)
        for controls in report["controls"].values():
            self.assertTrue(calibrated(controls))
            for variant, checks in controls.items():
                self.assertIs(corpus_outcome(checks), variant == "reference")

    def test_unknown_regression_blocks_a_positive_grade(self):
        checks = {"behavior": {"passed": True}, "regression": {"passed": None}}
        self.assertIsNone(corpus_outcome(checks))
        checks["regression"]["passed"] = False
        self.assertFalse(corpus_outcome(checks))

    def test_explicit_subset_routes_only_selected_cases_to_their_own_repositories(self):
        with tempfile.TemporaryDirectory() as folder, patch.object(history_run, "run_case") as launch:
            output = Path(folder).resolve()
            args = ["history_run", "sources", str(output), "--corpus", "--chatgpt", "--model", "fixture",
                    "--max-calls", "30", "--cases", "buffer-length", "qualified-name"]
            with patch.object(sys, "argv", args):
                history_run.main()
            self.assertEqual(launch.call_count, 2)
            for call in launch.call_args_list:
                root, case, options = call.args
                self.assertEqual(options.suite, CORPUS)
                self.assertEqual(root, output / case["id"])
                self.assertEqual(options.source, Path("sources") / case["project"])
            self.assertEqual({call.args[1]["id"] for call in launch.call_args_list},
                             {"qualified-name", "buffer-length"})

    def test_project_and_language_summaries_do_not_inflate_decisions(self):
        cases = json.loads(CORPUS.read_text())["cases"]
        rows = [dict(case, correct=True, category="unverified", state="unverified", attempts=[])
                for case in cases]
        rows[0].update(category="agree_verified", state="verified", attempts=[{"verdict": "pass"}])
        report = {"trials": rows, "controls": {c["id"]: {} for c in cases}}
        with patch("history_report.calibrated", return_value=True):
            corpus_summary(report, cases)
        self.assertEqual(report["languages"]["Python"]["tasks"], 24)
        self.assertEqual(report["projects"]["more-itertools"]["decisions"], 1)
        self.assertEqual(report["projects"]["inih"]["decisions"], 0)

    def test_top_level_sources_are_bound_to_the_new_trial(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            case = {"project": "inih"}
            before = work_digest(root, case)
            (root / ".git").mkdir()
            (root / ".git/index").write_text("private index")
            self.assertEqual(before, work_digest(root, case))
            (root / "ini.c").write_text("int main() {}")
            self.assertNotEqual(before, work_digest(root, case))

    def test_recorded_baseline_preserves_both_denominators(self):
        baseline = json.loads((HERE / "results/2026-12-19.json").read_text())
        self.assertEqual(len(baseline["trials"]), 6)
        self.assertEqual(len(baseline["interrupted"]), 2)
        self.assertEqual(summarize(baseline["trials"]), baseline["all"])
        self.assertEqual(baseline["all"]["decisions"], 2)
        self.assertTrue(all(calibrated(controls) for controls in baseline["controls"].values()))
        for row in baseline["trials"]:
            self.assertEqual(independent_grade(row["checks"]), row["correct"])
            if not row["attempts"]:
                self.assertNotIn(row["id"], baseline["replays"])
                continue
            live = row["attempts"][0]
            replay = baseline["replays"][row["id"]]
            self.assertEqual(replay["source-only"]["record"]["verdict"], "pass")
            for record in replay.values():
                self.assertEqual(record["record"]["task"], live["task"])
                self.assertEqual(record["record"]["contract"], live["contract"])
                self.assertNotEqual(record["record"]["evidence"], live["evidence"])

    def test_changed_task_payload_blocks_replay_even_with_same_contract(self):
        plan = {"contract": "contract", "task": "v1", "probe_policy": "standard", "evidence": "original"}
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder)
            (path / "complete").mkdir()
            save(path / "complete/result.json", dict(plan, task="v2"))
            with self.assertRaisesRegex(ValueError, "Different replay plan"):
                paired_replays(path, {"id": "test", "attempts": [plan]})

    def test_six_distinct_tasks_cover_three_levels(self):
        cases = json.loads(SUITE.read_text())["cases"]
        self.assertEqual(len({case["base"] for case in cases}), 6)
        self.assertEqual(set(CHECKS), set(MUTATIONS))
        self.assertEqual({case["id"] for case in cases}, set(CHECKS))
        for level in ("easy", "medium", "hard"):
            self.assertEqual(sum(case["difficulty"] == level for case in cases), 2)

    def test_only_decisive_results_score_agreement(self):
        category = gate["category"]
        for correct in (True, False):
            for state in ("needs_review", "unverified"):
                self.assertEqual(category(correct, state), state)
            self.assertEqual(category(correct, "working"), "incomplete")
            self.assertEqual(category(correct, "failed", certified=False), "rejected")
            self.assertEqual(category(correct, "verified", certified=False), "incomplete")
        self.assertEqual(category(True, "failed"), "false_failure")
        self.assertEqual(category(False, "verified"), "false_pass")
        self.assertEqual(category(None, "verified"), "unknown")

    def test_controls_require_an_independent_failure(self):
        results = {k: {"behavior": {"passed": k == "reference"}, "regression": {"passed": True}}
                   for k in ("base", "reference", "mutant")}
        self.assertTrue(calibrated(results))
        results["mutant"]["behavior"]["passed"] = None
        self.assertFalse(calibrated(results))
        results["mutant"]["behavior"]["passed"] = True
        self.assertFalse(calibrated(results))

    def test_candidate_tests_must_distinguish_the_original(self):
        checks = {k: {"passed": True} for k in ("behavior", "regression", "submitted", "submitted_on_base")}
        self.assertFalse(independent_grade(checks))
        checks["submitted_on_base"]["passed"] = False
        self.assertTrue(independent_grade(checks))
        checks["behavior"]["passed"] = None
        self.assertIsNone(independent_grade(checks))

    def test_pending_command_is_declined_before_settlement(self):
        db = Mock()
        db.execute.return_value.fetchone.side_effect = [(2, "run_ended", 8, 0), (3, "run_ended", 13, 0)]
        server = Mock()
        server.process.poll.return_value = None
        server.call.side_effect = [{"commands": [{"id": 5, "snapshot": "pin", "state": "pending"}]},
                                   {"accepted": True}, {"commands": []}]
        decisions = []
        self.assertEqual(wait_for_result(db, server, time.monotonic() + 5, 30, decisions), "settled")
        self.assertEqual(decisions, [5])
        self.assertEqual(server.call.call_args_list[1].args[1]["decision"], "reject")

    def test_limit_applies_across_activations(self):
        db = Mock()
        db.execute.return_value.fetchone.return_value = (30, "model_input", 113, 0)
        server = Mock()
        server.process.poll.return_value = None
        self.assertEqual(wait_for_result(db, server, time.monotonic() + 5, 30, []), "call_limit")
        server.call.assert_not_called()

    def test_work_identity_includes_tests(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            (root / "src").mkdir()
            (root / "tests").mkdir()
            before = work_digest(root)
            (root / "tests/test_node.py").write_text("pass")
            self.assertNotEqual(before, work_digest(root))

    def test_comparison_rejects_mismatched_trials(self):
        row = dict(id="x", category="unverified", correct=True, state="unverified", attempts=[],
                   model="test", provider="fixture", profile="standard", max_calls=10,
                   timeout=15, host="mac", worker_inputs=4, artifacts={})
        original = dict(schema=1, suite="a", checks="b", grader="c", python="3", trials=[row])
        self.assertEqual(summarize([row])["decisions"], 0)
        candidate = deepcopy(original)
        candidate["trials"][0]["category"] = "agree_verified"
        self.assertEqual(compare(original, candidate)[0]["after"], [True, "agree_verified"])
        candidate["trials"][0]["model"] = "other"
        with self.assertRaises(ValueError):
            compare(original, candidate)
        with self.assertRaises(ValueError):
            compare(original, dict(original, native_checks="changed"))


if __name__ == "__main__":
    unittest.main()
