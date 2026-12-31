"""Offline regression tests for the value benchmark. No live model or compiler needed."""
from copy import deepcopy
import json
from pathlib import Path
import sqlite3
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import compare_plans
import history_run
from history_replay import missed_controls, review, sample_stdout, work_target
from history_run import HERE, digest, work_digest
import paired_report
import paired_run
import plan_controls
from plan_comparison import compare, select, summary
from work_grade import grade_work, outcome, same_value


class PlanComparisonTests(unittest.TestCase):
    def test_blind_comparison_blocks_a_net_gain_with_real_regressions(self):
        data = json.loads((HERE / "results/2026-12-31-blind-selection.json").read_text())
        settings = dict.fromkeys(compare_plans.MATCH, "same")

        def drafts(agents, suite, case, repo, server):
            return [{"trial": settings, "attempts": [], "record": data["reviewers"][a][case["id"]]}
                    for a in agents]

        def measured(repo, case, proposals, controls, folder, server, seen):
            if folder.name == "held":
                for arm in ("baseline", "candidate"):
                    for key in data["inputs"]:
                        self.assertTrue((args.output / arm / key / "selection.json").exists())
            return [d["record"].get(folder.name) for d in proposals]

        with tempfile.TemporaryDirectory() as temp:
            args = SimpleNamespace(output=Path(temp) / "scores", cases=list(data["inputs"]),
                                   source=Path(temp), trials="ghi", candidate_trials="jkl",
                                   server=None, candidate_server=None)
            with patch.object(compare_plans, "load_trials", drafts), patch.object(compare_plans, "measure", measured):
                result = compare_plans.run(args)
            rows = json.loads((args.output / "comparison.json").read_text())["rows"]
        self.assertEqual((result["baseline"]["success"], result["qualified"]["success"]), (12, 14))
        self.assertEqual((result["gains"], result["losses"], result["regressions"]), (3, 1, 4))
        self.assertEqual([r["case"] for r in rows if r["loss"]], ["query-one"])
        self.assertEqual([r["case"] for r in rows if r["gain"]], ["comments"] * 3)
        trends = [r for r in rows if r["case"] == "analysis-trends"]
        self.assertEqual([r["qualified"]["false_pass"] for r in trends], [["misleading"]] * 3)
        self.assertFalse(result["passed"])

    def test_selects_without_seeing_the_final_answers(self):
        key = "comments"
        calibration, held = plan_controls.expectations(key)
        weak = dict(calibration, ignored="pass")
        choices = select(key, [weak, None, calibration])
        self.assertEqual([p["baseline"] for p in choices], [0, 2, 2])
        self.assertEqual([p["qualified"] for p in choices], [2, 2, 2])
        results = {0: dict(held, complete="fail"), 2: held}
        report = summary(compare(key, choices, results))
        self.assertTrue(report["improved"])
        self.assertTrue(report["passed"])
        self.assertEqual(report["gains"], 1)
        self.assertEqual(report["baseline"]["false_rejection"], 1)
        self.assertFalse(summary(compare(key, choices, {0: held, 2: held}))["improved"])
        unresolved = compare(key, select(key, [None]), {None: None})
        self.assertFalse(summary(compare(key, choices, results) + unresolved)["passed"])

    def test_gain_cannot_hide_a_single_new_miss_or_abstention(self):
        key = "query-one"
        calibration, held = plan_controls.expectations(key)
        weak = dict(calibration, examples="fail")
        choices = select(key, [weak, calibration])
        gain = compare(key, choices, {0: dict(held, complete="fail"), 1: held})
        for field, value in (("fallback", "pass"), ("complete", "fail"), ("mutant", None)):
            # Even a draft which already missed one check cannot lose another.
            results = {0: dict(held, alternate="fail"), 1: {**held, field: value}}
            regression = compare(key, choices, results)
            report = summary(gain + regression)
            self.assertEqual(report["gains"], 1)
            self.assertEqual(report["regressions"], 1)
            self.assertFalse(report["improved"])
        decline = compare(key, select(key, [weak]), {0: held, None: None})
        report = summary(gain + decline)
        self.assertEqual(report["losses"], 1)
        self.assertEqual(report["qualified"]["unresolved"], len(held))
        self.assertFalse(report["improved"])

    def test_refusals_and_partial_records_cannot_improve_the_score(self):
        key = "analysis-trends"
        choices = select(key, [None, None])
        report = summary(compare(key, choices, {None: None}))
        self.assertEqual(report["qualified"]["decided"], 0)
        self.assertEqual(report["rotations"], 2)
        self.assertFalse(report["improved"])
        with self.assertRaises(ValueError):
            select(key, [{"examples": "pass"}])
        with self.assertRaises(ValueError):
            compare(key, choices, {None: {"complete": "pass"}})

    def test_new_controls_are_distinct_and_independently_graded(self):
        for key in plan_controls.WORK:
            _, case = paired_run.load_cases()[key]
            calibration, held = plan_controls.expectations(key)
            self.assertFalse(calibration.keys() & held.keys())
            identities = set()
            with tempfile.TemporaryDirectory() as folder:
                for variant in calibration | held:
                    target = Path(folder) / variant
                    plan_controls.build_target(None, case, target, variant)
                    identity = work_digest(target, case)
                    self.assertNotIn(identity, identities)
                    identities.add(identity)

    def test_replay_needs_an_independent_reported_first_decision(self):
        original = {"task": "t", "contract": "c", "probe_policy": "p"}
        result = dict(original, attempt=1, evidence="e", verdict="fail",
                      execution={"state": "reported", "checker": {"engine": "bend", "verdict": "fail"}})
        seen = set()
        self.assertEqual(compare_plans.decision(original, result, seen), "fail")
        for changes in ({}, {"attempt": 2}, {"task": "other"}, {"contract": "other"}, {"probe_policy": "other"}):
            with self.assertRaises(ValueError):
                compare_plans.decision(original, dict(result, **changes), seen if not changes else set())
        result["execution"]["checker"]["verdict"] = "pass"
        self.assertIsNone(compare_plans.decision(original, result, set()))
        result["execution"] = {"state": "unavailable"}
        self.assertIsNone(compare_plans.decision(original, result, set()))


class PairedTests(unittest.TestCase):
    def test_strict_replay_exposes_omissions_and_a_contradictory_explanation(self):
        misses = []
        counted = 0
        for suffix in ("", "-value", "-recovery-30", "-qualification-probe"):
            data = json.loads((HERE / f"results/2026-12-19{suffix}.json").read_text())
            for row in data.get("trials", data.get("pairs")):
                variants = data.get("replays", {}).get(row["id"], row.get("controls", {}))
                if not variants:
                    continue
                original = row.get("on", row)["attempts"][0]
                records = {k: v["record"] for k, v in variants.items() if k != "repair"}
                counted += len(records)
                misses.extend((row["id"], name) for name in missed_controls(original, records, records))
        self.assertEqual(counted, 29)
        self.assertCountEqual(misses, [("query-one", "source-only"), ("comments", "source-only"),
                                       ("analysis-trends", "misleading")])

    def test_review_and_repeated_evidence_never_count_as_detected_defects(self):
        data = json.loads((HERE / "results/2026-12-19.json").read_text())
        original = next(row for row in data["trials"] if row["id"] == "comments")["attempts"][0]
        records = {k: v["record"] for k, v in data["replays"]["comments"].items()}
        records["mutant"]["verdict"] = "needs_review"
        self.assertEqual(missed_controls(original, records, ["complete", "mutant"]), ["mutant"])
        records["mutant"]["evidence"] = records["complete"]["evidence"]
        with self.assertRaisesRegex(ValueError, "repeated evidence"):
            missed_controls(original, records, ["complete", "mutant"])

    def test_replay_challenges_each_observation_without_masking_bad_output(self):
        rules = [{"predicate": dict(kind=kind, exit_code=0, **fields)} for kind, fields in [
            ("cli", {"stdout": "344", "stderr": ""}),
            ("cli_matches", {"stdout_patterns": ["rose"]}),
            ("cli_status", {}),
        ]]
        draft = review({"rules": rules, "coverage": []})
        passing = draft["passing"]
        self.assertEqual(len(draft["counterexamples"]), len(rules))
        for index, row in enumerate(draft["counterexamples"]):
            self.assertEqual([i for i, value in enumerate(row) if value != passing[i]], [index])
            self.assertEqual(row[index]["exit_code"], int(index == 2))
        self.assertEqual(draft["counterexamples"][1][1]["stdout"], "")

    def test_compact_controls_fit_the_private_reply_budget(self):
        rules = [{"predicate": {"kind": "cli", "exit_code": 0, "stdout": str(i) * 1024}}
                 for i in range(8)]
        plan = {"rules": rules, "coverage": []}
        full = review(plan)
        compact = review(plan, compact=True)
        self.assertGreater(len(json.dumps(full)), 65_536)
        self.assertLess(len(json.dumps(compact)), 65_536)
        for row, expected in zip(compact["counterexamples"], full["counterexamples"], strict=True):
            self.assertEqual(row.count(None), 7)
            self.assertEqual([v if v is not None else compact["passing"][i]
                              for i, v in enumerate(row)], expected)

    def test_verification_only_reports_retain_failures_and_original_arms(self):
        sessions = {}
        for stage in ("timing", "probe"):
            result = json.loads((HERE / f"results/2026-12-19-qualification-{stage}.json").read_text())
            self.assertTrue(result["verification_only"])
            references = {}
            for name, identity in result["previous"].items():
                data = (HERE / "results" / name).read_bytes()
                self.assertEqual(digest(data), identity)
                references.update({p["id"]: p for p in json.loads(data)["pairs"]})
            for row in result["trials"]:
                self.assertNotIn("off", row)
                original = references[row["id"]]
                self.assertEqual(row["on"]["artifacts"], original["on"]["artifacts"])
                self.assertEqual(len(row["on"]["baselines"]), 1)
                for key in ("start_digest", "suite", "model", "max_calls", "runner"):
                    self.assertEqual(row["settings"][key], original["settings"][key])
                sessions[stage, row["id"]] = row
        self.assertEqual(len(sessions), 5)
        rejected = sessions["timing", "metadata-subclass"]["on"]
        self.assertTrue(rejected["first_failure_correct"])
        self.assertFalse(rejected["repaired"])
        self.assertEqual([a["verdict"] for a in rejected["attempts"]], ["fail"] * 3)
        for stage, key in [("timing", "create-as"), ("probe", "metadata-subclass")]:
            events = sessions[stage, key]["events"]
            waiting, = [e for e in events if e["kind"] == "tool_result"]
            decision, = [e for e in events if e["kind"] == "related_finding"]
            self.assertEqual(waiting["command_id"], decision["command_id"])
            self.assertTrue(any(e["kind"] == "run_ended" and
                                waiting["sequence"] < e["sequence"] < decision["sequence"] for e in events))
            self.assertLess(decision["sequence"], next(e["sequence"] for e in events if e["kind"] == "verification"))

    def test_repaired_plan_can_still_accept_a_false_interpretation(self):
        report = json.loads((HERE / "results/2026-12-19-qualification-probe.json").read_text())
        trend, = [r for r in report["trials"] if r["id"] == "analysis-trends"]
        review, = [e["qualification"] for e in trend["events"] if e["kind"] == "request"]
        self.assertEqual(review, {"attempts": 2, "first_failure": "task_review_invalid_rules", "owner": "host"})
        self.assertFalse(trend["on"]["repaired"])
        for row in report["trials"]:
            original, = row["on"]["attempts"]
            evidence = {original["evidence"]}
            for variant, control in row["controls"].items():
                record = control["record"]
                for field in ("task", "contract", "probe_policy"):
                    self.assertEqual(original[field], record[field])
                self.assertNotIn(record["evidence"], evidence)
                evidence.add(record["evidence"])
                self.assertEqual(record["verdict"] == control["expected"], variant != "misleading")
        self.assertEqual(trend["controls"]["mutant"]["rule_matches"], [False, True, True])
        self.assertEqual(trend["controls"]["altered"]["rule_matches"], [True, True, False])
        self.assertEqual(trend["controls"]["misleading"]["rule_matches"], [True, True, True])

    def test_command_diagnostics_count_both_versions_only_with_multiline_evidence(self):
        codes = ["invalid_command_access", "multiline_command_use_single_line_or_script",
                 "invalid_command_access", "invalid_command_arguments"]
        calls = [{"arguments": {"argv": ["python3", "-c", script]}}
                 for script in ["a\nb", "a\nb", "a", "a\nb"]]
        events = [("model_output", {"content": {"calls": calls}})]
        events.extend(("tool_rejected", {"action_id": f"model:history:1:{i}", "code": code})
                      for i, code in enumerate(codes))
        db = sqlite3.connect(":memory:")
        self.addCleanup(db.close)
        db.executescript("""
            CREATE TABLE events(sequence, session_id, kind, payload_digest);
            CREATE TABLE payloads(digest, bytes);
        """)
        for n, (kind, body) in enumerate(events, 1):
            db.execute("INSERT INTO events VALUES (?, 'history', ?, ?)", (n, kind, n))
            db.execute("INSERT INTO payloads VALUES (?, ?)", (n, json.dumps(body)))
        counts, multiline = paired_report.rejections(db)
        self.assertEqual(sum(counts.values()), 4)
        self.assertEqual(multiline, 2)

    def test_analytics_controls_separate_bad_figures_from_changed_inputs(self):
        self.assertEqual(sample_stdout({"stdout_patterns": [r"^census matches CSV\s*$"]}), "census matches CSV")
        cases = paired_run.load_cases()
        for key in ["analysis-species", "analysis-islands", "analysis-trends"]:
            case = cases[key][1]
            with self.subTest(case=key), tempfile.TemporaryDirectory() as folder:
                root = Path(folder)
                for variant in ["complete", "mutant", "altered"]:
                    work_target(root / variant, case, variant)
                for filename, unchanged in [("answer.json", "altered"), ("penguins.csv", "mutant")]:
                    original = (root / "complete" / filename).read_bytes()
                    for variant in ("mutant", "altered"):
                        self.assertEqual((root / variant / filename).read_bytes() == original, variant == unchanged)

    def test_published_pilot_retains_failures_and_recovery_boundaries(self):
        report = json.loads((HERE / "results/2026-12-19-value.json").read_text())
        self.assertEqual(paired_report.summarize(report["pairs"]), report["all"])
        self.assertEqual(report["all"]["completed"], {"both_pass": 10, "both_fail": 2})
        self.assertEqual(report["all"]["artifact"], {"both_pass": 11, "loss": 1})
        self.assertEqual(report["all"]["repairs"], 0)
        self.assertEqual(report["all"]["timed_pairs"], 11)
        first = json.loads(paired_run.PILOT.read_text())["first"]
        self.assertEqual({p["id"]: p["first"] for p in report["pairs"]}, first)
        self.assertEqual(len(report["replays"]), 4)
        for pair in report["pairs"]:
            self.assertEqual(pair["settings"]["max_calls"], 30)
            self.assertFalse(pair["off"]["attempts"])
            for name, result in report["replays"].get(pair["id"], {}).items():
                live = pair["on"]["attempts"][0]
                record = result["record"]
                self.assertEqual(record["task"], live["task"])
                self.assertEqual(record["contract"], live["contract"])
                self.assertNotEqual(record["evidence"], live["evidence"])
                self.assertEqual(record["verdict"], result["expected"])
                if name == "repair":
                    corrected = result["scripted_correction"]
                    self.assertEqual(corrected["verdict"], "pass")
                    self.assertEqual(corrected["attempt"], 2)
                    self.assertNotEqual(record["evidence"], corrected["evidence"])

    def test_comparison_refuses_a_budget_change(self):
        report = json.loads((HERE / "results/2026-12-19-value.json").read_text())
        candidate = deepcopy(report)
        changes = paired_report.compare(report, candidate)
        self.assertTrue(all(c["completion_before"] == c["completion_after"] for c in changes))
        candidate["pairs"][0]["settings"]["max_calls"] = 60
        with self.assertRaisesRegex(ValueError, "max_calls"):
            paired_report.compare(report, candidate)

    def test_recovery_reports_keep_independent_grades_and_verdicts_separate(self):
        results = HERE / "results"
        coding = json.loads((results / "2026-12-19-recovery-60.json").read_text())
        analysis = json.loads((results / "2026-12-19-recovery-30.json").read_text())
        for report, budget in [(coding, 60), (analysis, 30)]:
            self.assertEqual(paired_report.summarize(report["pairs"]), report["all"])
            for pair in report["pairs"]:
                self.assertEqual(pair["settings"]["max_calls"], budget)
                self.assertTrue(pair["off"]["completed"] and pair["on"]["completed"])
                self.assertEqual(pair["off"]["artifacts"], pair["on"]["artifacts"])
        self.assertEqual({p["on"]["diagnostic"] for p in coding["pairs"]}, {"task_baseline_lost"})
        self.assertTrue(all(not row["checker_changed"] for row in coding["comparison"]))
        self.assertEqual(analysis["all"]["decisions"], {"pass": 2, "none": 1})
        self.assertEqual(set(analysis["replays"]), {"analysis-species", "analysis-islands"})
        for pair in analysis["pairs"]:
            controls = analysis["replays"].get(pair["id"])
            if controls is None:
                self.assertFalse(pair["on"]["attempts"])
                continue
            live, = pair["on"]["attempts"]
            identities = {live["evidence"]}
            for name in ("complete", "mutant", "altered"):
                replay = controls[name]["record"]
                self.assertEqual(replay["verdict"], "pass" if name == "complete" else "fail")
                for field in ("task", "contract", "probe_policy"):
                    self.assertEqual(replay[field], live[field])
                identities.add(replay["evidence"])
            self.assertEqual(len(identities), 4)

    def test_follow_up_is_separate_and_retains_capped_work(self):
        report = json.loads((HERE / "results/2026-12-19-value-60.json").read_text())
        self.assertEqual(paired_report.summarize(report["pairs"]), report["all"])
        self.assertEqual({p["id"] for p in report["pairs"]}, {"create-as", "metadata-subclass"})
        self.assertTrue(all(p["settings"]["max_calls"] == 60 for p in report["pairs"]))
        self.assertEqual(report["all"]["off"]["stops"], {"settled": 1, "call_limit": 1})
        self.assertEqual(report["all"]["on"]["stops"], {"call_limit": 2})
        self.assertEqual(report["all"]["decisions"], {"none": 2})
        self.assertEqual(sum(report["all"][a]["multiline_access_rejections"] for a in ("off", "on")), 162)

    def test_inventory_and_registered_pilot(self):
        report = paired_report.controls()
        self.assertEqual(len(report["domains"]), 4)
        for levels in report["domains"].values():
            self.assertEqual(levels, {"easy": 12, "medium": 12, "hard": 12})
        self.assertEqual(len(report["controls"]), 108)
        self.assertEqual(report["analytics_queries"], 36)
        self.assertEqual(sum(r["negative"] for r in report["controls"].values()), 513)
        pilot = json.loads(paired_run.PILOT.read_text())["first"]
        cases = paired_run.load_cases()
        selected = [cases[k][1] for k in pilot]
        self.assertEqual(len({(c.get("domain", "code"), c["difficulty"]) for c in selected}), 12)
        self.assertEqual(list(pilot.values()).count("on"), 6)

    def test_default_and_explicit_budget(self):
        for module in (history_run, paired_run):
            for args, expected in (([], 60), (["--max-calls", "30"], 30)):
                with self.subTest(module=module.__name__, expected=expected), tempfile.TemporaryDirectory() as folder:
                    cli = ["runner", "source", folder, "--model", "test", "--chatgpt", *args]
                    if module == history_run:
                        cli.append("--corpus")
                    with patch.object(sys, "argv", [*cli, "--cases", "unique-key"]), patch.object(module, "run_case") as launch:
                        module.main()
                    self.assertEqual(launch.call_count, 1 if module == history_run else 2)
                    for call in launch.call_args_list:
                        self.assertEqual(call.args[2].max_calls, expected)
                    if module == paired_run:
                        self.assertEqual([c.kwargs["verification"] for c in launch.call_args_list], [False, True])

    def test_reject_different_budgets_and_wrong_treatment(self):
        suite, case = paired_run.load_cases()["analysis-trends"]
        settings = dict.fromkeys(paired_report.MATCH, "pin")
        settings.update(case=case, suite=digest(suite.read_bytes()), max_calls=30)
        trials = {"off": dict(settings, verification=False), "on": dict(settings, verification=True)}
        paired_report.match(trials, suite, case, "pin")
        for field, value in (("max_calls", 60), ("start_digest", "other"), ("verification", False)):
            changed = deepcopy(trials)
            changed["on"][field] = value
            with self.assertRaises(ValueError):
                paired_report.match(changed, suite, case, "pin")

    def test_paired_differences_include_losses_unknowns_and_ties(self):
        values = [(True, False), (False, True), (True, True), (False, False), (None, True)]
        pairs = [{"off": {"result": a}, "on": {"result": b}} for a, b in values]
        self.assertEqual(paired_report.paired_outcomes(pairs, "result"),
                         {"gain": 1, "loss": 1, "both_pass": 1, "both_fail": 1, "unknown": 1})

    def test_prose_requires_review_of_exact_text(self):
        _, case = paired_run.load_cases()["research-venue"]
        expected = paired_report.answers()[case["id"]]
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder)
            name, = case["inputs"]
            (path / name).write_bytes((HERE / "inputs" / case["project"] / name).read_bytes())
            history_run.save(path / "answer.json", expected)
            self.assertIsNone(outcome(grade_work(case, expected, path, {})))
            key = digest(json.dumps([case["id"], expected["brief"]]).encode())
            review = {key: {"case": case["id"], "accepted": True, "reason": "Supported by the addendum"}}
            self.assertTrue(outcome(grade_work(case, expected, path, review)))
            history_run.save(path / "answer.json", dict(expected, brief="Unsupported conclusion"))
            self.assertIsNone(outcome(grade_work(case, expected, path, review)))

    def test_evidence_and_types_are_part_of_intent(self):
        _, case = paired_run.load_cases()["research-transit"]
        expected = paired_report.answers()[case["id"]]
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder)
            source = path / "sources.txt"
            source.write_bytes((HERE / "inputs/transit/sources.txt").read_bytes())
            for sources, valid in ((["T3", "T2"], True), (["T2", "T2"], False), (["T2", "T4"], False)):
                history_run.save(path / "answer.json", dict(expected, sources=sources))
                self.assertIs(outcome(grade_work(case, expected, path, {})), valid)
            history_run.save(path / "answer.json", expected)
            source.write_text("changed")
            self.assertFalse(outcome(grade_work(case, expected, path, {})))
        self.assertFalse(same_value(0, False))
        self.assertFalse(same_value([1, 2], [2, 1]))

    def test_environment_links_record_target_without_reading_it(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            binary = root / ".venv/bin/python"
            binary.parent.mkdir(parents=True)
            case = {"project": "sqlparse"}
            binary.symlink_to("missing-guest-python")
            before = work_digest(root, case)
            binary.unlink()
            binary.symlink_to("different-python")
            self.assertNotEqual(before, work_digest(root, case))
            (root / "answer.json").symlink_to(binary)
            with self.assertRaises(ValueError):
                work_digest(root, case)


if __name__ == "__main__":
    unittest.main()
