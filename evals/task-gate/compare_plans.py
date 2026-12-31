"""Compare first available and mutation-qualified plans from matched native Rexy trials."""
import argparse
from dataclasses import dataclass
import json
from pathlib import Path
import tempfile

from history_grade import grade
from history_replay import replay
from history_report import observe, payload
from history_run import ROOT, SUITE, database, digest, prepare, save, work_digest
from paired_run import load_cases, prepare_work, source_for
from plan_comparison import compare, select, summary
from plan_controls import SELECTORS, WORK, build_target, expectations


MATCH = ("host", "model", "provider", "profile", "max_calls", "timeout", "runner")


@dataclass(frozen=True)
class Selection:
    repo: Path
    case: dict
    drafts: list
    held: dict
    choices: list
    folder: Path
    server: Path


def load_trials(roots, suite, case, repo, server):
    """Check that the two selection methods draw from identical native sessions."""
    with tempfile.TemporaryDirectory() as scratch:
        workspace = Path(scratch) / "workspace"
        setup = prepare if suite == SUITE else prepare_work
        setup(repo, case, workspace)
        start = work_digest(workspace, case)
    required = {"start_digest": start, "case": case, "suite": digest(suite.read_bytes()),
                "server": digest(server.read_bytes()), "verification": True}
    drafts = []
    for root in roots:
        folder = root / case["id"] / "on"
        trial = json.loads((folder / "trial.json").read_text())
        if any(trial[k] != v for k, v in required.items()):
            raise ValueError(f"Different trial inputs in {folder}")
        if trial["stop"] == "interrupted" or trial["work_digest"] != work_digest(folder / "workspace", case):
            raise ValueError(f"Unfinished or modified trial in {folder}")
        observed = observe(folder, trial)
        if drafts:
            for field in (*MATCH, "revision"):
                if trial[field] != drafts[0]["trial"][field]:
                    raise ValueError(f"Different {field} in {folder}")
            if observed["artifacts"] != drafts[0]["artifacts"]:
                raise ValueError("Different checker builds")
        draft = {"trial": trial, "stop": observed["stop"], "artifacts": observed["artifacts"],
                 "attempts": observed["attempts"]}
        if observed["attempts"]:
            first = observed["attempts"][0]
            if first["attempt"] != 1:
                raise ValueError("Missing first attempt")
            with database(folder) as db:
                draft["plan"] = payload(db, first["task"])
        drafts.append(draft)
    return drafts


def decision(original, result, seen):
    """Count only fresh reported Bend decisions for the frozen task."""
    if result["attempt"] != 1 or result["evidence"] in seen:
        raise ValueError("Repeated evidence or later attempt")
    if any(result[k] != original[k] for k in ("task", "contract", "probe_policy")):
        raise ValueError("Replay identity changed")
    seen.add(result["evidence"])
    execution = result["execution"]
    checker = execution.get("checker", {})
    if (execution["state"] == "reported" and checker.get("engine") == "bend"
            and checker.get("verdict") == result["verdict"] and result["verdict"] in ("pass", "fail")):
        return result["verdict"]
    return None


def check_selector(repo, case, target, variant):
    """Confirm real tests exercise the requested change on both source revisions."""
    checks = grade(repo, case, "candidate", target)
    expected = {"behavior": variant not in ("broken", "mutant"), "regression": True,
                "submitted": variant != "broken",
                "submitted_on_base": variant in ("unrelated", "source-only", "mutant", "ignored", "fallback")}
    if any(checks[name]["passed"] is not value for name, value in expected.items()):
        raise ValueError(f"Uncalibrated {case['id']}/{variant}: {checks}")
    return checks


def measure(repo, case, drafts, controls, folder, server, seen):
    """Replay each variant in a fresh workspace and retain the independent grade."""
    folder.mkdir()
    outcomes = [None if not d["attempts"] else {} for d in drafts]
    for variant in controls:
        with tempfile.TemporaryDirectory() as temporary:
            target = Path(temporary) / "target"
            build_target(repo, case, target, variant)
            if case["id"] in SELECTORS:
                checks = check_selector(repo, case, target, variant)
                save(folder / (variant + ".checks.json"), checks)
            for index, draft in enumerate(drafts):
                if not draft["attempts"]:
                    continue
                root = folder / f"{index}-{variant}"
                # Target already contains exactly the submitted tests for this variant.
                with tempfile.TemporaryDirectory() as scratch:
                    result = replay(root, repo, draft["trial"], draft["plan"], "complete",
                                    target, scratch, binary=server,
                                    compact=draft["artifacts"]["revision"].startswith("14-"))
                save(root / "result.json", result)
                outcomes[index][variant] = decision(draft["attempts"][0], result, seen)
    return outcomes


def calibrate(args, trials, server, output, seen):
    suites = load_cases()
    output.mkdir(mode=0o700)
    pending = {}
    for key in args.cases:
        suite, case = suites[key]
        repo = source_for(args.source, suite, case)
        drafts = load_trials(trials, suite, case, repo, server)
        folder = output / key
        folder.mkdir()
        for draft in drafts:
            for attempt in draft["attempts"]:
                if attempt["evidence"] in seen:
                    raise ValueError("Repeated original evidence")
                seen.add(attempt["evidence"])
        calibration, held = expectations(key)
        measured = measure(repo, case, drafts, calibration, folder / "calibration", server, seen)
        choices = select(key, measured)
        save(folder / "selection.json", {"drafts": drafts, "calibration": measured, "choices": choices})
        pending[key] = Selection(repo, case, drafts, held, choices, folder, server)
    return pending


def score(group, seen):
    results = measure(group.repo, group.case, group.drafts, group.held,
                      group.folder / "held", group.server, seen)
    save(group.folder / "held.json", results)
    return {None: None, **dict(enumerate(results))}


def run(args):
    """Lock the choices for every case before opening any scoring workspace."""
    args.output.mkdir(mode=0o700, parents=True)
    seen = set()
    base = calibrate(args, args.trials, args.server, args.output / "baseline", seen)
    candidate = base
    if args.candidate_trials:
        candidate = calibrate(args, args.candidate_trials, args.candidate_server, args.output / "candidate", seen)

    rows = []
    for key in args.cases:
        original, revised = base[key], candidate[key]
        for field in MATCH:
            if original.drafts[0]["trial"][field] != revised.drafts[0]["trial"][field]:
                raise ValueError(f"Different {field} across builds")
        orders = zip(original.choices, revised.choices, strict=True)
        pairs = [dict(old, qualified=new["qualified"]) for old, new in orders]
        before = score(base[key], seen)
        after = before if candidate is base else score(candidate[key], seen)
        rows.extend(compare(key, pairs, before, after))
    report = summary(rows)
    save(args.output / "comparison.json", {"summary": report, "rows": rows})
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path, help="Parent of the pinned justhtml clone")
    parser.add_argument("output", type=Path)
    parser.add_argument("--trials", type=Path, nargs="+", required=True, help="Ordered paired_run roots")
    supported = [*SELECTORS, *WORK]
    parser.add_argument("--cases", nargs="+", choices=supported, default=supported)
    parser.add_argument("--server", type=Path, default=ROOT / "target/debug/rexy-server")
    parser.add_argument("--candidate-server", type=Path)
    parser.add_argument("--candidate-trials", type=Path, nargs="+", help="Separate matched build and trials")
    args = parser.parse_args()
    args.server = args.server.resolve()
    if bool(args.candidate_server) != bool(args.candidate_trials):
        parser.error("Provide both candidate options or neither")
    roots = args.trials + (args.candidate_trials or [])
    if len(args.trials) < 2 or len({p.resolve() for p in roots}) != len(roots):
        parser.error("Provide at least two distinct trial roots")
    if args.candidate_trials:
        if len(args.candidate_trials) != len(args.trials):
            parser.error("Use equal proposal budgets")
        args.candidate_server = args.candidate_server.resolve()
    if len(set(args.cases)) != len(args.cases):
        parser.error("Duplicate case")
    report = run(args)
    print(json.dumps(report, indent=2))
    if not report["passed"]:
        raise SystemExit("Require a strict gain, no regressions and all selected plans correct")


if __name__ == "__main__":
    main()
