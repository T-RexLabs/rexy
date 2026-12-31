"""Replay a qualified CLI plan against the upstream source and a known defect, without live calls."""
import argparse
import difflib
import json
from pathlib import Path
import re
import shutil
import tempfile
import threading
import time

from history_grade import mutate
from history_report import certificates, payload, registry
import corpus_grade
from history_run import HERE, ROOT, database, digest, prepare, rpc, save, standard_server, unpack
from paired_run import prepare_work
from work_grade import grade_work, outcome


def sample_stdout(predicate):
    if "stdout" in predicate:
        return predicate["stdout"]
    patterns = predicate.get("stdout_patterns", [])
    # Construct only simple literal samples. Rexy validates all synthetic
    # observations against the original patterns before admitting the task.
    lines = []
    for pattern in patterns:
        literal = pattern.removeprefix("^").removesuffix("$").removesuffix(r"\s*")
        lines.append(literal if re.fullmatch(r"[a-zA-Z0-9 _-]+", literal) else pattern)
    return "\n".join(lines)


def review(plan, samples=None, *, compact=False):
    # Reconstruct synthetic controls only. Rexy measures real baselines again.
    passing = []
    for rule in plan["rules"]:
        predicate = rule["predicate"]
        if predicate["kind"] not in ("cli", "cli_status", "cli_matches"):
            raise ValueError("This replay supports CLI plans only")
        sample = {"kind": "process", "exit_code": predicate["exit_code"],
                  "stdout": sample_stdout(predicate)}
        if samples and str(len(passing)) in samples:
            if predicate["kind"] != "cli_matches":
                raise ValueError("Only a pattern check needs a supplied example")
            sample["stdout"] = samples[str(len(passing))]
        if "stderr" in predicate:
            sample["stderr"] = predicate["stderr"]
        passing.append(sample)
    controls = []
    for index, value in enumerate(passing):
        predicate = plan["rules"][index]["predicate"]
        if predicate["kind"] == "cli_status":
            wrong = dict(value, exit_code=int(value["exit_code"] == 0))
        else:
            wrong = dict(value, stdout="" if value["stdout"] else "unexpected")
        row = [None] * len(passing) if compact else passing.copy()
        row[index] = wrong
        controls.append(row)
    return {"accepted": True, "rules": plan["rules"], "coverage": plan["coverage"],
            "passing": passing, "counterexamples": controls}


def source_patch(workspace, target, variant):
    lines = ["*** Begin Patch"]
    revisions = {}
    files = list((target / "src").rglob("*.py"))
    if (target / "more_itertools").exists():
        files = [target / "more_itertools/more.py"]
    if (target / "answer.json").exists():
        files = list(target.iterdir())
    if variant == "complete":
        files.extend((target / "tests").rglob("*.py"))
    for after in sorted(files):
        path = str(after.relative_to(target))
        before = workspace / path
        if not before.exists() and path == "answer.json":
            lines.append("*** Add File: " + path)
            lines.extend("+" + line for line in after.read_text().splitlines())
            continue
        if after.read_bytes() == before.read_bytes():
            continue
        revisions[path] = digest(before.read_bytes()).split(":")[1]
        lines.append("*** Update File: " + path)
        delta = difflib.unified_diff(before.read_text().splitlines(), after.read_text().splitlines())
        lines.extend("@@" if line.startswith("@@") else line for line in list(delta)[2:])
    lines.append("*** End Patch")
    return rpc["call"]("workspace.apply_patch", patch="\n".join(lines), revisions=revisions, preview=False)


class Replay(rpc["ScriptedProvider"]):
    def answer(self, context):
        if context["session"] != rpc["SESSION"]:
            request = json.loads(context["messages"][0]["text"])
            if not request["host_owned"]:
                raise ValueError("Expected host review")
            return {"finish": "reply", "text": json.dumps(self.server.review)}
        if self.server.read_first:
            # A coverage entry can refer to the read result at sequence six.
            name, = self.server.read_first
            self.server.read_first = []
            return {"finish": "turn_tools", "calls": [rpc["read"](name)]}
        if not self.server.edited:
            self.server.edited = True
            return {"finish": "work", "calls": [self.server.patch], "progress": {
                "objective": "Apply the requested change", "next_step": "Update the package source",
                "intent": {"profile": "feature", "constraints": ["Keep existing behavior"],
                           "acceptance": [self.server.prompt]}}}
        if self.server.repair and any(m["kind"] == "goal_retry" for m in context["messages"]):
            change = self.server.repair
            self.server.repair = None
            return {"finish": "turn_tools", "calls": [change]}
        return {"finish": "reply", "text": "Ready for verification."}


def replay(root, repo, trial, plan, variant, target, scratch, *, handler=Replay,
           binary=ROOT / "target/debug/rexy-server", samples=None, compact=False):
    workspace = root / "workspace"
    root.mkdir(mode=0o700)
    if "inputs" in trial["case"]:
        prepare_work(HERE / "inputs", trial["case"], workspace)
    else:
        prepare(repo, trial["case"], workspace)
    with rpc["ThreadingHTTPServer"](("127.0.0.1", 0), handler) as provider:
        provider.errors = []
        provider.edited = False
        provider.read_first = trial["case"].get("inputs", [])
        provider.prompt = trial["case"]["prompt"]
        provider.review = review(plan, samples, compact=compact)
        provider.patch = source_patch(workspace, target, variant)
        provider.repair = None
        if variant == "repair":
            fixed = Path(scratch) / "fixed"
            work_target(fixed, trial["case"], "complete")
            provider.repair = source_patch(target, fixed, variant)
        rpc["configure_loopback"](root, provider.server_port)
        env = rpc["child_environment"](root, {rpc["LOOPBACK_KEY_ENV"]: "loopback", "TMPDIR": scratch})
        for key in list(env):
            if key.startswith("REXY_") and key not in (rpc["LOOPBACK_KEY_ENV"], "REXY_IMPROVEMENT_AUTOMATION"):
                del env[key]
        executable = standard_server(binary, scratch)
        server = rpc["Server"](executable, workspace, root / "state", env, [])
        threading.Thread(target=provider.serve_forever, daemon=True).start()
        try:
            server.call("initialize", {"version": rpc["PROTOCOL_VERSION"]})
            session = {"session": rpc["SESSION"]}
            server.call("session.open", session)
            server.call("session.verification", {**session, "enabled": True})
            server.call("session.send", {**session, "message_id": variant, "text": provider.prompt})
            deadline = time.monotonic() + 600
            with database(root) as db:
                while time.monotonic() < deadline:
                    if db.execute("SELECT count(*) FROM verifications").fetchone()[0] >= (2 if variant == "repair" else 1):
                        break
                    if provider.errors or db.execute(
                        "SELECT 1 FROM events WHERE kind='run_ended' AND NOT EXISTS(SELECT 1 FROM verifications)"
                    ).fetchone():
                        raise RuntimeError(f"No verdict, inspect {root} and {provider.errors}")
                    time.sleep(0.25)
                else:
                    raise TimeoutError(variant)
        finally:
            server.close()
            provider.shutdown()
    if variant == "repair":
        target = fixed
    paths = list(provider.patch["arguments"]["revisions"])
    if (target / "answer.json").exists():
        paths.append("answer.json")
    for path in paths:
        if (workspace / path).read_bytes() != (target / path).read_bytes():
            raise ValueError("Replay edit did not match the requested source")
    with database(root) as db:
        records = certificates(db, plan["source_sequence"], [], registry(root), session=rpc["SESSION"])
        if variant == "repair":
            if [r["verdict"] for r in records[:2]] != ["fail", "pass"] or provider.repair:
                raise ValueError("Expected a failed check and a scripted correction after feedback")
            if records[0]["evidence"] == records[1]["evidence"]:
                raise ValueError("Repeated evidence after correction")
            save(root / "correction.json", records[:2])
        return records[0]


def work_target(target, case, variant):
    """Prepare a good result, a realistic error, or a correct result with altered evidence."""
    target.mkdir()
    name, = case["inputs"]
    shutil.copyfile(HERE / "inputs" / case["project"] / name, target / name)
    expected = json.loads((HERE / "answers.json").read_text())[case["id"]]
    answer = dict(expected)
    if variant in ("mutant", "repair"):
        answer.update({
            "ops-queue": {"next": ["Q20", "Q14", "Q15"]},
            "research-museum": {"source": "M3"},
            "research-transit": {"bikes_allowed": True},
            "analysis-species": {"total": 342},
            "analysis-islands": {"Torgersen": {**expected.get("Torgersen", {}), "missing_n": 0}},
            "analysis-trends": {"equal_weight_g": 85.8},
        }[case["id"]])
    elif variant == "misleading" and case["id"] == "analysis-trends":
        answer["brief"] += " The share of heavier Gentoo penguins fell in 2009."
    elif variant == "altered":
        text = (target / name).read_text()
        if name == "penguins.csv":
            # A change in bill length leaves species counts untouched.
            (target / name).write_text(text.replace("39.1,", "39.2,", 1))
        else:
            (target / name).write_text(text.replace("08:40", "08:41") if "08:40" in text else text.replace("10:30", "10:31"))
    save(target / "answer.json", answer)
    reviews = {}
    if "brief" in expected:
        identity = digest(json.dumps([case["id"], answer["brief"]]).encode())
        reviews[identity] = {"case": case["id"], "accepted": variant != "misleading",
                             "reason": "Gentoo share rose from 34/109 to 43/119" if variant == "misleading"
                             else "Reference control"}
    if outcome(grade_work(case, expected, target, reviews)) != (variant == "complete"):
        raise ValueError("Invalid replay control")


def missed_controls(original, records, required):
    """Grade every required variant against an independent expectation."""
    seen = {original["evidence"]}
    misses = []
    for variant in required:
        result = records[variant]
        if (result["attempt"] != 1 or result["evidence"] in seen or
                any(result[k] != original[k] for k in ("task", "contract", "probe_policy"))):
            raise ValueError(f"{variant}: changed plan or repeated evidence")
        seen.add(result["evidence"])
        execution = result["execution"]
        checker = execution.get("checker", {})
        expected = "pass" if variant == "complete" else "fail"
        if (result["verdict"] != expected or execution["state"] != "reported" or
                checker.get("engine") != "bend" or checker.get("verdict") != expected):
            misses.append(variant)
    return misses


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path)
    parser.add_argument("trial", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--server", type=Path, default=ROOT / "target/debug/rexy-server")
    parser.add_argument("--samples", type=Path, help="JSON example stdout by zero-based pattern rule index")
    parser.add_argument("--require-correct", action="store_true",
                        help="Require a reported Bend decision matching every independent control")
    parser.add_argument("--variants", nargs="+", choices=("complete", "source-only", "mutant", "altered", "repair", "misleading"))
    args = parser.parse_args()
    trial = json.loads((args.trial / "trial.json").read_text())
    if trial["server"] != digest(args.server.read_bytes()):
        raise ValueError("Use the original server build for replay")
    with database(args.trial.resolve()) as db:
        artifacts = registry(args.trial)
        original = certificates(db, trial["source"], trial["updates"], artifacts)[0]
        plan = payload(db, original["task"])
    output = args.output.resolve()
    output.mkdir(mode=0o700, parents=True, exist_ok=False)
    case = trial["case"]
    variants = ["complete", "mutant"]
    if "inputs" in case:
        variants.extend(["altered", "repair"])
        if case["id"] == "analysis-trends":
            variants.append("misleading")
    elif "project" not in case:
        variants.insert(1, "source-only")
    elif case["id"] not in ("unique-key", "metadata-subclass"):
        parser.error("No replay patch for this project case")
    if args.variants and set(args.variants) - set(variants):
        parser.error("Unsupported variant for this case")
    required = [name for name in variants if name != "repair"]
    if args.require_correct and args.variants and set(required) - set(args.variants):
        parser.error("--require-correct needs every control except the optional repair")
    records = {}
    for variant in args.variants or variants:
        print(trial["case"]["id"], variant, flush=True)
        with tempfile.TemporaryDirectory() as scratch:
            target = Path(scratch) / "target"
            if "inputs" in case:
                work_target(target, case, variant)
            else:
                unpack(args.source, case["reference"], target)
                if variant == "mutant":
                    if "project" in case:
                        corpus_grade.mutate(target / corpus_grade.PACKAGES[case["project"]], case)
                    else:
                        mutate(target, case)
            samples = json.loads(args.samples.read_text()) if args.samples else None
            result = replay(output / variant, args.source, trial, plan, variant, target, scratch,
                            binary=args.server.resolve(), samples=samples,
                            compact=artifacts["revision"].startswith("14-"))
        if (result["attempt"] != 1 or result["evidence"] == original["evidence"] or
                any(result[key] != original[key] for key in ("task", "contract", "probe_policy"))):
            raise ValueError("Replay plan or approved contract changed")
        save(output / variant / "result.json", result)
        records[variant] = result
        print("fail -> pass" if variant == "repair" else result["verdict"], flush=True)
    if args.require_correct:
        misses = missed_controls(original, records, required)
        if misses:
            raise SystemExit("Unmet replay controls: " + ", ".join(misses))


if __name__ == "__main__":
    main()
