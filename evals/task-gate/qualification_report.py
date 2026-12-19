"""Audit verification-only follow-ups separately from the original matched trials."""
import argparse
import json
from pathlib import Path
import tempfile

from history_report import certificates, payload, registry
from history_run import HERE, SESSION, database, digest, rpc, save, work_digest
from paired_report import MATCH, answers, assess, grade
from paired_run import CORPUS, SUITE, load_cases, prepare, prepare_work, source_for


def review_events(root):
    """Keep the order of approvals and review decisions without disclosing private rules."""
    events = []
    with database(root) as db:
        records = db.execute("""
            SELECT sequence, kind, at_ms, bytes FROM events JOIN payloads ON digest=payload_digest
            WHERE session_id=? AND kind IN ('task_qualification_started', 'request', 'goal_retry',
                'goal_proposal_rejected', 'related_finding', 'tool_result', 'verification', 'run_ended')
            ORDER BY sequence
        """, (SESSION,))
        for seq, kind, at, data in records:
            body = json.loads(data)
            row = {"sequence": seq, "kind": kind, "at_ms": at}
            if kind == "tool_result":
                if not isinstance(body, dict) or body.get("approval_required") is not True or "command_id" not in body:
                    continue
                row.update(command_id=body["command_id"])
            elif kind == "related_finding":
                if "command_completion" not in body:
                    continue
                status = body["command_completion"]
                row.update(command_id=status["id"], state=status["state"])
            elif kind == "request":
                row.update(qualification=body.get("qualification"))
            elif kind == "goal_proposal_rejected":
                row.update(code=body["code"])
            elif kind == "verification":
                row.update(verdict=body["verdict"], evidence=body["evidence_digest"])
            events.append(row)
    return events


def measure(root, source, reference, reviews, keys):
    key = reference["id"]
    suite, case = load_cases()[key]
    repo = source_for(source, suite, case)
    trial = json.loads((root / "trial.json").read_text())
    if trial["verification"] is not True or trial["case"] != case or trial["suite"] != digest(suite.read_bytes()):
        raise ValueError(f"Different task or treatment for {key}")
    for field in MATCH:
        if field not in ("case", "server", "revision") and trial[field] != reference["settings"][field]:
            raise ValueError(f"Changed {field} for {key}")
    with tempfile.TemporaryDirectory() as folder:
        start = Path(folder) / "workspace"
        setup = prepare if suite in (CORPUS, SUITE) else prepare_work
        setup(repo, case, start)
        if work_digest(start, case) != trial["start_digest"]:
            raise ValueError(f"Changed starting files for {key}")
    result = assess(root, trial, lambda path: grade(repo, suite, case, path, keys, reviews))
    if result["artifacts"] != reference["on"]["artifacts"]:
        raise ValueError(f"Different checker artifacts for {key}")
    events = review_events(root)
    verdicts = [(e["evidence"], e["verdict"]) for e in events if e["kind"] == "verification"]
    if verdicts != [(a["evidence"], a["verdict"]) for a in result["attempts"]]:
        raise ValueError(f"Different verification history for {key}")
    return {"id": key, "settings": {k: trial[k] for k in MATCH if k != "case"},
            "events": events, "on": result}


def controls(root, row):
    """Recheck every saved first observation with its live plan and a new evidence ID."""
    original = row["on"]["attempts"][0]
    evidence = {a["evidence"] for a in row["on"]["attempts"]}
    results = {}
    variants = ["complete", "mutant"]
    if row["id"] == "analysis-trends":
        variants.extend(["altered", "misleading"])
    for variant in variants:
        folder = root / row["id"] / variant
        record = json.loads((folder / "result.json").read_text())
        with database(folder) as db:
            first = certificates(db, row["on"]["source"], [], registry(folder), rpc["SESSION"])[0]
            measurements = payload(db, first["evidence"])["body"]["observation"]["observations"]
        if first != record or first["attempt"] != 1 or first["evidence"] in evidence:
            raise ValueError(f"Incorrect first observation for {variant}")
        if any(first[k] != original[k] for k in ("task", "contract", "probe_policy")):
            raise ValueError(f"Changed plan for {variant}")
        evidence.add(first["evidence"])
        matches = [a == b for a, b in zip(measurements["expected"], measurements["observed"], strict=True)]
        if len(matches) != first["rules"]:
            raise ValueError(f"Missing measurements for {variant}")
        results[variant] = {"expected": "pass" if variant == "complete" else "fail",
                            "rule_matches": matches, "record": first}
    return results


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument("--trials", type=Path, required=True)
    parser.add_argument("--source", type=Path, required=True)
    parser.add_argument("--previous", type=Path, nargs="+", required=True)
    parser.add_argument("--reviews", type=Path)
    parser.add_argument("--cases", nargs="+")
    parser.add_argument("--replays", type=Path)
    args = parser.parse_args()
    reviews = json.loads(args.reviews.read_text()) if args.reviews else {}
    keys = answers()
    rows = []
    previous = {}
    seen = set()
    for path in args.previous:
        data = path.read_bytes()
        report = json.loads(data)
        previous[path.name] = digest(data)
        for group in ("files", "inputs"):
            if any(digest((HERE / name).read_bytes()) != expected for name, expected in report[group].items()):
                raise ValueError(f"Changed {group} in {path.name}")
        for pair in report["pairs"]:
            key = pair["id"]
            if args.cases and key not in args.cases:
                continue
            if key in seen:
                raise ValueError(f"Duplicate task {key}")
            seen.add(key)
            row = measure(args.trials / key / "on", args.source, pair, reviews, keys)
            if args.replays:
                row["controls"] = controls(args.replays, row)
            rows.append(row)
    if args.cases and sorted(seen) != sorted(args.cases):
        raise ValueError("Expected distinct tasks present in the previous reports")
    if len({r["settings"]["server"] for r in rows}) != 1:
        raise ValueError("Expected one server build")
    files = {name: digest((HERE / name).read_bytes())
             for name in ("qualification_report.py", "paired_run.py", "history_replay.py")}
    save(args.output, {"schema": 1, "verification_only": True, "previous": previous, "files": files,
                       "reviews": reviews, "trials": rows})


if __name__ == "__main__":
    main()
