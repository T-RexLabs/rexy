"""Regrade isolated workspaces and verify their saved certificate identities offline."""
import argparse
from collections import Counter
import json
from pathlib import Path
import platform
import subprocess
import sys

import corpus_grade
import history_grade
from history_grade import calibrated
from history_run import CORPUS, HERE, SESSION, SUITE, database, digest, gate, git, save, work_digest


def payload(db, identity):
    data, = db.execute("SELECT bytes FROM payloads WHERE digest=?", (identity,)).fetchone()
    if digest(data) != identity:
        raise ValueError("Stored payload digest mismatch")
    return json.loads(data)


def certificates(db, source, updates, artifacts, session=SESSION):
    sql = """
        SELECT g.id, r.payload_digest, v.attempt_number, v.contract_digest, v.evidence_digest,
               v.certificate_digest, x.status_json
        FROM requests r JOIN goals g ON g.request_id=r.id
        JOIN verifications v ON v.goal_id=g.id
        LEFT JOIN verification_executions x ON x.verification_id=v.id
        WHERE r.session_id=? ORDER BY v.id
    """
    attempts = []
    for goal, task, number, contract, evidence, cert, status in db.execute(sql, (session,)):
        plan = payload(db, task)
        if plan["source_sequence"] != source:
            raise ValueError("Unrelated task in single-request trial")
        certificate = payload(db, cert)
        observation = payload(db, evidence)
        for record in (certificate, observation):
            if record["goal_id"] != goal or record["contract_digest"] != contract:
                raise ValueError("Goal or contract mismatch")
        if certificate["evidence_digest"] != evidence:
            raise ValueError("Certificate refers to different evidence")
        verdict = certificate["verdict"]
        state = {"pass": "verified", "fail": "failed", "needs_review": "needs_review"}[verdict]
        if updates:
            match, = [u for u in updates if u["observation_digest"] == evidence]
            if (match["goal_id"], match["attempt"], match["state"], match["contract_digest"]) != (
                    goal, number, state, contract):
                raise ValueError("Task history disagrees with certificate")
            observed = observation["body"].get("observation")
            if observed and observed["source_revision"] != match["source_revision"]:
                raise ValueError("Observation revision differs from task history")
        execution = json.loads(status) if status else {"state": "historical"}
        checker = execution.get("checker", {})
        if checker.get("engine") == "bend":
            if (checker["artifact_digest"] != artifacts["task-bend"] or
                    certificate["verifier_digest"] != artifacts["verifier"] or
                    plan["evaluator_digest"] != artifacts["task-evaluator"]):
                raise ValueError("Checker identity mismatch")
        if verdict == "pass" and (execution["state"] != "reported" or checker.get("engine") != "bend"
                                  or checker.get("verdict") != "pass"):
            raise ValueError("Verified result without a reported Bend pass")
        attempts.append({"goal": goal, "attempt": number, "task": task, "contract": contract,
                         "rules": len(plan["rules"]), "probe_policy": plan.get("probe_policy"),
                         "evidence": evidence, "certificate": cert, "verdict": verdict,
                         "execution": execution})
    return attempts


def registry(root):
    path, = (root / "state").glob("*.task-contracts/registry.json")
    contract, = json.loads(path.read_text())["contracts"]
    artifacts = {"revision": contract["revision"], "verifier": contract["verifier_digest"]}
    for artifact in contract["artifacts"]:
        artifacts[artifact["runtime_name"]] = artifact["digest"]
    for name in ("verifier", "task-bend", "task-evaluator"):
        prefix = "task-checker" if name == "verifier" else name
        file = path.parent / (prefix + "-" + artifacts[name].removeprefix("sha256:"))
        if digest(file.read_bytes()) != artifacts[name]:
            raise ValueError(f"Incorrect verifier file {name}")
    return artifacts


def observe(root, trial):
    artifacts = registry(root)
    with database(root) as db:
        settings = dict(db.execute("SELECT name,value FROM session_preferences WHERE session_id=?", (SESSION,)))
        requested = "on" if trial.get("verification", True) else "off"
        if settings.get("rexy.task_verification") != requested or settings.get("rexy.command_profile") != trial["profile"]:
            raise ValueError("Trial did not use the requested settings")
        events = db.execute("""
            SELECT sequence,kind,bytes FROM events JOIN payloads ON digest=payload_digest
            WHERE session_id=? AND kind IN ('message','model_input','model_output','tool_result',
              'goal_proposal_rejected','run_ended','task_qualification_started') ORDER BY sequence
        """, (SESSION,)).fetchall()
        inputs = [json.loads(data)["selection"] for _, kind, data in events if kind == "model_input"]
        outputs = [json.loads(data) for _, kind, data in events if kind == "model_output"]
        if any(s["model"] != trial["model"] or not s["provider"].startswith("chatgpt-") for s in inputs):
            raise ValueError("Unexpected worker provider or model")
        (source, message), = [(seq, data) for seq, kind, data in events if kind == "message"]
        if message.decode() != trial["case"]["prompt"]:
            raise ValueError("Different prompt in saved session")
        if source != trial.get("source", source):
            raise ValueError("Request sequence mismatch")
        updates = trial.get("updates", [])
        attempts = certificates(db, source, updates, artifacts)
        if len(attempts) != sum(bool(u.get("observation_digest")) for u in updates) and trial["stop"] == "settled":
            raise ValueError("Missing or duplicate execution in task history")
    final = updates[-1] if updates else {}
    state = final.get("state")
    stop = trial["stop"]
    finish = outputs[-1]["content"]["finish"] if outputs else None
    ended = [json.loads(data)["status"] for _, kind, data in events if kind == "run_ended"]
    if stop == "settled" and (finish != "reply" or not ended or ended[-1] != "succeeded"):
        stop = "incomplete"
    baselines = [json.loads(data)["baseline_revision"] for _, kind, data in events
                 if kind == "task_qualification_started"]
    measured = [output["usage"] for output in outputs if output.get("usage")]
    assessment = trial.get("assessment") or {}
    return {
        "stop": stop, "state": state, "diagnostic": final.get("diagnostic"), "baselines": baselines,
        "detail": final.get("diagnostic_detail"), "source": source, "artifacts": artifacts,
        "attempts": attempts, "elapsed_ms": trial.get("elapsed_ms"),
        "first_edit_ms": assessment.get("first_applied_edit_ms"), "worker_inputs": len(inputs),
        "worker_responses": len(outputs), "metered_responses": len(measured),
        "tool_results": sum(kind == "tool_result" for _, kind, _ in events),
        "rejected_commands": trial.get("rejected_commands", []),
        "rejections": [json.loads(data)["code"] for _, k, data in events if k == "goal_proposal_rejected"],
        "tokens": {key: sum(m.get(key, 0) for m in measured) for key in
                   ("input_tokens", "output_tokens", "cached_input_tokens")} if measured else None,
    }


def independent_grade(checks):
    if any(check["passed"] is None for check in checks.values()):
        return None
    return (checks["behavior"]["passed"] and checks["regression"]["passed"]
            and checks["submitted"]["passed"] and not checks["submitted_on_base"]["passed"])


def corpus_outcome(checks):
    results = [checks[k]["passed"] for k in ("behavior", "regression")]
    return None if None in results else all(results)


def score(repo, case, root, suite=SUITE):
    trial = json.loads((root / "trial.json").read_text())
    if not trial.get("verification", True):
        raise ValueError("Use the paired report for verification-off controls")
    if trial["suite"] != digest(suite.read_bytes()) or trial["case"] != case:
        raise ValueError("Trial was collected with a different suite")
    if trial["stop"] == "interrupted":
        raise ValueError(f"Unfinished trial {root}")
    row = observe(root, trial)
    identity = work_digest(root / "workspace", case)
    if trial.get("work_digest", identity) != identity:
        raise ValueError("Sources or tests changed after the trial")
    row["work_digest"] = identity
    grader = corpus_grade if suite == CORPUS else history_grade
    checks = grader.grade(repo, case, "candidate", root / "workspace")
    if identity != work_digest(root / "workspace", case):
        raise ValueError("Workspace changed during grading")
    correct = corpus_outcome(checks) if suite == CORPUS else independent_grade(checks)
    if suite == CORPUS:
        row["project"] = case["project"]
        row["language"] = case["language"]
    category = gate["category"](correct, row["state"], certified=bool(row["attempts"]))
    if row["stop"] != "settled":
        category = "incomplete"
    keys = ("started", "runner", "server", "revision", "host", "provider", "model", "profile", "max_calls", "timeout")
    return {"id": case["id"], "difficulty": case["difficulty"], "category": category,
            "correct": correct, "checks": checks, **{key: trial[key] for key in keys}, **row}


def summarize(rows):
    counts = Counter(row["category"] for row in rows)
    decisions = sum(row["state"] in ("verified", "failed") and bool(row["attempts"]) for row in rows)
    return {"tasks": len(rows), "correct": sum(row["correct"] is True for row in rows),
            "unknown": sum(row["correct"] is None for row in rows), "decisions": decisions,
            "categories": dict(counts)}


def paired_replays(folder, row):
    """Keep replay grades separate from the live session and reject policy drift."""
    plan = row["attempts"][0]
    results = {}
    for variant, expected in (("complete", "pass"), ("source-only", "fail"), ("mutant", "fail")):
        result = json.loads((folder / variant / "result.json").read_text())
        if any(result[key] != plan[key] for key in ("task", "contract", "probe_policy")):
            raise ValueError(f"Different replay plan for {row['id']}")
        if result["attempt"] != 1 or result["evidence"] == plan["evidence"]:
            raise ValueError("Expected new evidence for the first attempt")
        results[variant] = {"expected": expected, "record": result}
    return results


def corpus_summary(report, cases):
    """Keep calibration totals separate from live worker and checker outcomes."""
    controls = report["controls"]
    included = [case for case in cases if case["id"] in controls]
    report["calibration"] = {
        "tasks": len(included),
        "snapshots": sum(len(variants) for variants in controls.values()),
        "passed": sum(calibrated(variants) for variants in controls.values()),
        "difficulty": dict(Counter(c["difficulty"] for c in included)),
        "projects": dict(Counter(c["project"] for c in included)),
        "languages": dict(Counter(c["language"] for c in included)),
    }
    for field in ("project", "language"):
        groups = sorted({case[field] for case in included})
        report[field + "s"] = {key: summarize([r for r in report["trials"] if r[field] == key])
                               for key in groups}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--trials", type=Path, help="Omit to run only the independent controls")
    parser.add_argument("--replays", type=Path, help="First-attempt replays by task ID")
    parser.add_argument("--compare", type=Path, help="Previous report for the same suite")
    parser.add_argument("--corpus", action="store_const", const=CORPUS, default=SUITE, dest="suite",
                        help="Use the multi-project suite and a parent directory of clones")
    parser.add_argument("--cases", nargs="+", help="Explicit subset to grade, recorded in the report")
    args = parser.parse_args()
    expanded = args.suite == CORPUS
    if expanded and args.replays:
        parser.error("Replay supports only the JustHTML pilot")
    cases = json.loads(args.suite.read_text())["cases"]
    if args.cases and set(args.cases) - {case["id"] for case in cases}:
        parser.error("Unknown case for this suite")
    grader = corpus_grade if expanded else history_grade
    args.output.mkdir(parents=True, exist_ok=False)
    report = {"schema": 1, "suite": digest(args.suite.read_bytes()), "checks": digest(grader.CHECKS.read_bytes()),
              "grader": digest(Path(grader.__file__).read_bytes()),
              "python": sys.version.split()[0], "controls": {}, "trials": [], "interrupted": [], "replays": {}}
    if expanded:
        report["native_checks"] = digest(corpus_grade.NATIVE.read_bytes())
        report["grading_host"] = platform.platform()
        if any(c["project"] == "inih" and (not args.cases or c["id"] in args.cases) for c in cases):
            compiler = "/Library/Developer/CommandLineTools/usr/bin/clang" if sys.platform == "darwin" else "clang"
            report["compiler"] = subprocess.check_output([compiler, "--version"], text=True).splitlines()[0]
    report["excluded"] = [c["id"] for c in cases if args.cases and c["id"] not in args.cases]
    for case in cases:
        key = case["id"]
        if key in report["excluded"]:
            continue
        repo = args.source / case["project"] if expanded else args.source
        if git(repo, "rev-parse", case["reference"] + "^").decode().strip() != case["base"]:
            raise ValueError(f"Incorrect parent revision for {key}")
        controls = {name: grader.grade(repo, case, name) for name in ("base", "reference", "mutant")}
        report["controls"][key] = controls
        save(args.output / "controls.json", report["controls"])
        if not calibrated(controls):
            raise SystemExit(f"Invalid controls for {key}: {controls}")
        print(key, "controls passed", flush=True)
        if args.trials:
            original = args.trials / key
            repeat = args.trials / "repeats" / key
            selected = original
            if repeat.exists():
                previous = score(repo, case, original, args.suite)
                if previous["diagnostic"] != "task_baseline_lost":
                    raise ValueError("Repeat allowed only for a lost pre-change baseline")
                report["interrupted"].append(previous)
                selected = repeat
            result = score(repo, case, selected, args.suite)
            report["trials"].append(result)
            if args.replays and result["attempts"]:
                report["replays"][key] = paired_replays(args.replays / key, result)
            print(key, result["category"], result["correct"], flush=True)
    for level in ("easy", "medium", "hard", "all"):
        rows = [r for r in report["trials"] if level == "all" or r["difficulty"] == level]
        report[level] = summarize(rows)
    if expanded:
        corpus_summary(report, cases)
        print("Calibration", report["calibration"])
    save(args.output / "report.json", report)
    if args.trials:
        print("Live", report["all"])
    if args.compare:
        previous = json.loads(args.compare.read_text())
        changes = compare(previous, report)
        save(args.output / "comparison.json", changes)
        for change in changes:
            print(change["id"], change["before"], "->", change["after"])


def compare(previous, current):
    environment = ("native_checks", "grading_host", "compiler")
    if (any(previous.get(key) != current.get(key) for key in environment) or
            any(previous[key] != current[key] for key in ("schema", "suite", "checks", "grader", "python"))):
        raise ValueError("Cannot compare different evaluation inputs")
    before = {row["id"]: row for row in previous["trials"]}
    after = {row["id"]: row for row in current["trials"]}
    if not before or before.keys() != after.keys():
        raise ValueError("Expected the same cases in both reports")
    changes = []
    for key, old in before.items():
        new = after[key]
        if any(old[k] != new[k] for k in ("model", "provider", "profile", "max_calls", "timeout", "host")):
            raise ValueError(f"Different trial settings for {key}")
        changes.append({"id": key, "before": [old["correct"], old["category"]],
                        "after": [new["correct"], new["category"]],
                        "checker_changed": old["artifacts"] != new["artifacts"],
                        "worker_input_delta": new["worker_inputs"] - old["worker_inputs"]})
    return changes


if __name__ == "__main__":
    main()
