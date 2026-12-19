"""Measure the incremental value of verification from matched, frozen Work sessions."""
import argparse
from collections import Counter
import json
from pathlib import Path
import platform
from statistics import median
import tempfile

import analysis_check
import corpus_grade
import history_grade
import work_grade
from history_report import certificates, observe, registry
from history_run import CORPUS, HERE, SESSION, SUITE, database, digest, prepare, rpc, save, work_digest
from paired_run import PILOT, load_cases, prepare_work, source_for

MATCH = ("case", "suite", "start_digest", "runner", "server", "revision", "host", "provider",
         "model", "profile", "max_calls", "timeout")


def answers():
    pilot = json.loads((HERE / "answers.json").read_text())
    extended = json.loads((HERE / "extended_answers.json").read_text())
    if pilot.keys() & extended.keys():
        raise ValueError("Duplicate answer key")
    return pilot | extended


def controls():
    cases = load_cases()
    keys = answers()
    noncode = {k for k, (s, _) in cases.items() if s not in (CORPUS, SUITE)}
    if keys.keys() != noncode:
        raise ValueError("Expected exactly one answer per non-programming case")
    report = {"domains": {}, "inputs": {}, "controls": {}, "analytics_queries": analysis_check.check(keys)}
    for key, (suite, case) in cases.items():
        domain = case.get("domain", "code")
        report["domains"].setdefault(domain, Counter())[case["difficulty"]] += 1
        if key in keys:
            for name in case["inputs"]:
                path = HERE / "inputs" / case["project"] / name
                report["inputs"][str(path.relative_to(HERE))] = digest(path.read_bytes())
            report["controls"][key] = work_grade.calibrate(case, keys[key])
    return report


def match(trials, suite, case, initial):
    off, on = trials["off"], trials["on"]
    if off["verification"] is not False or on["verification"] is not True:
        raise ValueError("Expected one verification-off and one verification-on session")
    for field in MATCH:
        if off[field] != on[field]:
            raise ValueError(f"Unmatched {field} for {case['id']}")
    if off["case"] != case or off["suite"] != digest(suite.read_bytes()) or off["start_digest"] != initial:
        raise ValueError("Changed case or starting files")


def grade(repo, suite, case, path, keys, reviews):
    if suite == SUITE:
        checks = history_grade.grade(repo, case, "candidate", path)
    elif suite == CORPUS:
        checks = corpus_grade.grade(repo, case, "candidate", path)
    else:
        return work_grade.grade_work(case, keys[case["id"]], path, reviews)
    result = {k: v["passed"] for k, v in checks.items()}
    if result.get("submitted_on_base") is not None:
        result["submitted_on_base"] = not result["submitted_on_base"]
    return result


def rejections(db):
    """Relate command errors to worker arguments without publishing command text."""
    events = db.execute("""
        SELECT sequence, kind, bytes FROM events JOIN payloads ON digest=payload_digest
        WHERE session_id=? AND kind IN ('model_output','tool_rejected') ORDER BY sequence
    """, (SESSION,))
    calls = {}
    counts = Counter()
    multiline = 0
    for sequence, kind, data in events:
        event = json.loads(data)
        if kind == "model_output":
            for index, call in enumerate(event["content"].get("calls", [])):
                args = call.get("arguments", {})
                if isinstance(args, dict) and isinstance(args.get("argv"), list):
                    calls[f"model:{SESSION}:{sequence}:{index}"] = args["argv"]
        else:
            counts[event["code"]] += 1
            argv = calls.get(event.get("action_id"), [])
            if event["code"] in ("invalid_command_access", "multiline_command_use_single_line_or_script") and any(
                "\n" in str(a) for a in argv[1:]
            ):
                multiline += 1
    return dict(counts), multiline


def assess(root, trial, evaluate):
    row = observe(root, trial)
    case = trial["case"]
    with database(root) as db:
        row["tool_rejections"], row["multiline_access_rejections"] = rejections(db)
    if not trial["verification"] and (row["baselines"] or row["attempts"] or row["state"]):
        raise ValueError("Control session used verification")
    path = root / "workspace"
    identity = work_digest(path, case)
    if row["stop"] == "interrupted" and row["worker_inputs"] == trial["max_calls"]:
        # A .venv symlink interrupted final digest capture on the original SQL pair.
        # The database proves the input count. Timing and the original file pin are absent.
        row["stop"] = "call_limit"
        row["late_digest"] = True
    elif identity != trial.get("work_digest"):
        raise ValueError("Unpinned or changed workspace")
    row["work_digest"] = identity
    row["checks"] = evaluate(path)
    if work_digest(path, case) != identity:
        raise ValueError("Workspace changed while grading")
    row["correct"] = work_grade.outcome(row["checks"])
    row["completed"] = row["correct"] if row["stop"] == "settled" else False
    row["decision"] = None
    if row["stop"] == "settled" and row["attempts"] and row["state"] in ("verified", "failed"):
        row["decision"] = row["attempts"][-1]["verdict"]
        if row["decision"] != {"verified": "pass", "failed": "fail"}[row["state"]]:
            raise ValueError("Final state disagrees with last certificate")
    failures = [a for a in row["attempts"] if a["verdict"] == "fail"]
    row["first_failure_correct"] = None
    if (root / "failure.json").exists():
        snapshot = json.loads((root / "failure.json").read_text())
        previous = root / "first-failure"
        if not failures or failures[0]["evidence"] != snapshot["evidence"]:
            raise ValueError("Wrong failure snapshot")
        if work_digest(previous, case) != snapshot["work_digest"]:
            raise ValueError("Changed failure snapshot")
        row["first_failure_correct"] = work_grade.outcome(evaluate(previous))
    row["failure_observed"] = bool(failures)
    row["repaired"] = row["first_failure_correct"] is False and row["completed"] is True
    row["started"] = trial["started"]
    return row


def measure(pair, source, suite, case, keys, reviews):
    trials = {arm: json.loads((pair / arm / "trial.json").read_text()) for arm in ("off", "on")}
    repo = source_for(source, suite, case)
    with tempfile.TemporaryDirectory() as folder:
        start = Path(folder) / "workspace"
        setup = prepare if suite in (CORPUS, SUITE) else prepare_work
        setup(repo, case, start)
        match(trials, suite, case, work_digest(start, case))

    def evaluate(path):
        return grade(repo, suite, case, path, keys, reviews)

    rows = {arm: assess(pair / arm, trial, evaluate) for arm, trial in trials.items()}
    if rows["off"]["artifacts"] != rows["on"]["artifacts"]:
        raise ValueError("Mismatched checker artifacts")
    settings = {k: trials["on"][k] for k in MATCH if k != "case"}
    return {"id": case["id"], "domain": case.get("domain", "code"), "difficulty": case["difficulty"],
            "first": min(rows, key=lambda a: rows[a]["started"]), "settings": settings, **rows}


def paired_outcomes(pairs, field):
    result = Counter()
    for pair in pairs:
        off, on = pair["off"][field], pair["on"][field]
        if None in (off, on):
            result["unknown"] += 1
        elif off == on:
            result["both_pass" if on else "both_fail"] += 1
        else:
            result["gain" if on else "loss"] += 1
    return dict(result)


def replay_results(root, pair):
    """Revalidate the first checker execution, including the task and contract identities."""
    original = pair["on"]["attempts"][0]
    results = {}
    for folder in sorted(root.iterdir()):
        if not folder.is_dir():
            continue
        record = json.loads((folder / "result.json").read_text())
        with database(folder) as db:
            attempts = certificates(db, pair["on"]["source"], [], registry(folder), rpc["SESSION"])
            retry = db.execute("SELECT 1 FROM events WHERE kind='goal_retry'").fetchone()
        if record != attempts[0] or record["attempt"] != 1 or record["evidence"] == original["evidence"]:
            raise ValueError("Expected new evidence for a first-attempt replay")
        if any(original[k] != record[k] for k in ("task", "contract", "probe_policy")):
            raise ValueError("Replay did not reproduce the original plan")
        expected = {"complete": "pass", "mutant": "fail", "altered": "fail", "repair": "fail"}[folder.name]
        results[folder.name] = {"expected": expected, "record": record}
        if folder.name == "repair":
            correction = json.loads((folder / "correction.json").read_text())
            if not retry or correction != attempts[:2] or [a["verdict"] for a in correction] != ["fail", "pass"]:
                raise ValueError("Missing recovery evidence")
            second = correction[1]
            if (second["attempt"] != 2 or second["evidence"] == record["evidence"]
                    or any(second[k] != record[k] for k in ("task", "contract", "probe_policy", "goal"))):
                raise ValueError("The correction changed the goal or reused the first evidence")
            results[folder.name]["scripted_correction"] = second
    if not {"complete", "mutant"} <= results.keys():
        raise ValueError("Expected both a passing and a failing control")
    return results


def summarize(pairs):
    on = [p["on"] for p in pairs]
    timed = [p for p in pairs if all(p[a]["elapsed_ms"] is not None for a in ("off", "on"))]
    deltas = [p["on"]["elapsed_ms"] - p["off"]["elapsed_ms"] for p in timed]
    summary = {
        "pairs": len(pairs),
        "completed": paired_outcomes(pairs, "completed"),
        "artifact": paired_outcomes(pairs, "correct"),
        "timed_pairs": len(timed),
        "median_paired_elapsed_delta_ms": median(deltas) if deltas else None,
        "decisions": dict(Counter(r["decision"] or "none" for r in on)),
        "false_pass": sum(r["decision"] == "pass" and r["correct"] is False for r in on),
        "false_fail": sum(r["decision"] == "fail" and r["correct"] is True for r in on),
        "ungraded_decisions": sum(bool(r["decision"]) and r["correct"] is None for r in on),
        "failure_sessions": sum(r["failure_observed"] for r in on),
        "known_initial_defects": sum(r["first_failure_correct"] is False for r in on),
        "repairs": sum(r["repaired"] for r in on),
    }
    for arm in ("off", "on"):
        rows = [p[arm] for p in pairs]
        summary[arm] = {
            "stops": dict(Counter(r["stop"] for r in rows)),
            "completed": sum(r["completed"] is True for r in rows),
            "correct_artifacts": sum(r["correct"] is True for r in rows),
            "unknown_artifacts": sum(r["correct"] is None for r in rows),
            "worker_inputs": sum(r["worker_inputs"] for r in rows),
            "worker_responses": sum(r["worker_responses"] for r in rows),
            "metered_responses": sum(r["metered_responses"] for r in rows),
            "reported_worker_tokens": {k: sum((r["tokens"] or {}).get(k, 0) for r in rows)
                                       for k in ("input_tokens", "cached_input_tokens", "output_tokens")},
            "rejected_tools": sum(sum(r["tool_rejections"].values()) for r in rows),
            "multiline_access_rejections": sum(r["multiline_access_rejections"] for r in rows),
            "rejected_commands": sum(len(r["rejected_commands"]) for r in rows),
            "total_tokens_including_review": None,
        }
    return summary


def compare(previous, current):
    """Compare like-for-like evaluation results while allowing a different Rexy build."""
    for field in ("files", "inputs", "grading_host", "python"):
        if previous[field] != current[field]:
            raise ValueError(f"Different {field} in paired reports")
    before = {pair["id"]: pair for pair in previous["pairs"]}
    after = {pair["id"]: pair for pair in current["pairs"]}
    if not before or before.keys() != after.keys():
        raise ValueError("Different paired cases")
    changes = []
    for key, old in before.items():
        new = after[key]
        for field in MATCH:
            if field not in ("case", "server", "revision") and old["settings"][field] != new["settings"][field]:
                raise ValueError(f"Different {field} for {key}")
        if old["first"] != new["first"]:
            raise ValueError(f"Different treatment order for {key}")
        changes.append({
            "id": key,
            "checker_changed": old["on"]["artifacts"] != new["on"]["artifacts"],
            "completion_before": [old[a]["completed"] for a in ("off", "on")],
            "completion_after": [new[a]["completed"] for a in ("off", "on")],
            "decisions": [old["on"]["decision"], new["on"]["decision"]],
            "worker_input_delta": {a: new[a]["worker_inputs"] - old[a]["worker_inputs"] for a in ("off", "on")},
        })
    return changes


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument("--trials", type=Path, help="Omit to run only offline calibration")
    parser.add_argument("--source", type=Path, default=Path(".research/corpus"))
    parser.add_argument("--reviews", type=Path, help="Brief decisions keyed by case and text digest")
    parser.add_argument("--replays", type=Path, help="Optional offline controls organized by case ID")
    parser.add_argument("--compare", type=Path, help="Prior matched report for the same cases and budget")
    parser.add_argument("--cases", nargs="+", help="Defaults to the registered paired pilot")
    args = parser.parse_args()
    if args.output.exists():
        parser.error("Choose a new report path")
    if not args.trials and (args.compare or args.replays or args.reviews or args.cases):
        parser.error("Supply --trials to use live report options")
    report = controls()
    report["grading_host"] = platform.platform()
    report["python"] = platform.python_version()
    report["files"] = {p.name: digest(p.read_bytes()) for p in
                       [HERE / name for name in ("work.json", "extended.json", "answers.json",
                        "extended_answers.json", "work_grade.py", "corpus_grade.py", "corpus_checks.py",
                        "ini_checks.cpp", "history_grade.py", "history_checks.py", "paired_report.py",
                        "history_report.py", "pilot.json", "analysis_queries.json", "analysis_check.py")]}
    if args.trials:
        cases = load_cases()
        selected = args.cases or list(json.loads(PILOT.read_text())["first"])
        if len(set(selected)) != len(selected) or set(selected) - cases.keys():
            parser.error("Use unique known case IDs")
        reviews = json.loads(args.reviews.read_text()) if args.reviews else {}
        keys = answers()
        pairs = [measure(args.trials / k, args.source, *cases[k], keys, reviews) for k in selected]
        report["reviews"] = reviews
        report["pairs"] = pairs
        if args.replays:
            report["replays"] = {p["id"]: replay_results(args.replays / p["id"], p)
                                 for p in pairs if p["on"]["attempts"]}
        report["all"] = summarize(pairs)
        for group in ("domain", "difficulty"):
            report[group] = {k: summarize([p for p in pairs if p[group] == k])
                             for k in sorted({p[group] for p in pairs})}
        if args.compare:
            report["comparison"] = compare(json.loads(args.compare.read_text()), report)
        print(json.dumps(report["all"], indent=2))
    args.output.parent.mkdir(exist_ok=True, parents=True)
    save(args.output, report)
    print(report["domains"])


if __name__ == "__main__":
    main()
