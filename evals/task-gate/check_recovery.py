"""Run a native, loopback-only regression for command recovery and input preservation."""
from copy import deepcopy
import json
from pathlib import Path
import tempfile

from history_replay import Replay, replay, work_target
from history_run import HERE, database, digest, rpc
from paired_run import load_cases


class Recovery(Replay):
    def review(self, request):
        original = (HERE / "inputs/penguins/penguins.csv").read_bytes()
        expected = digest(original).split(":")[1]
        files = request["baseline_files"]
        if files["sha256"] != {"penguins.csv": expected} or not files["covers_all_staged_files"]:
            raise ValueError("Missing or incorrect original input digest")
        draft = deepcopy(self.server.review)
        if not hasattr(self.server, "baseline"):
            self.server.baseline = request["baseline_revision"]
            if self.scenario == "complete":
                # This fails even on a correct workspace. A Python object is
                # not serialized JSON and the check never reaches its assertion.
                draft["rules"][0]["predicate"]["argv"] = [
                    "python3", "-c", "import json; json.loads({'private-marker': 0})"]
            else:
                for rule in draft["rules"]:
                    rule["predicate"]["argv"].append("private-marker" * 140)
        else:
            retry = request["host_retry"]
            if self.server.baseline != request["baseline_revision"] or request["coverage"] != draft["coverage"]:
                raise ValueError("Repair replaced the snapshot or requirement mapping")
            if self.scenario == "complete":
                if retry["code"] != "task_review_probe_invalid" or "TypeError" not in retry["detail"]:
                    raise ValueError("Expected the inline exception to reach private review")
            elif retry["code"] != "task_review_invalid_rules" or any(
                f"rules[{i}].predicate.argv" not in retry["detail"] for i in (0, 1)
            ):
                raise ValueError("Expected both argument errors in the single private retry")
        return {"finish": "reply", "text": json.dumps(draft)}

    def answer(self, context):
        if context["session"] != rpc["SESSION"]:
            return self.review(json.loads(context["messages"][0]["text"]))
        if "private-marker" in json.dumps(context):
            raise ValueError("Private reviewer data reached the worker")
        elif self.server.read_first:
            self.server.read_first = []
            command = next(t for t in context["turn_tools"] if t["name"] == "workspace.command")
            if "single-line expression" not in json.dumps(command):
                raise ValueError("Missing command guidance")
            return {"finish": "turn_tools", "calls": [
                rpc["call"]("workspace.command", argv=["python3", "-c", "a=1\nprint(a)"], preview=False)
            ]}
        elif not self.server.edited:
            codes = [json.loads(m["text"])["code"] for m in context["messages"] if m["kind"] == "tool_rejected"]
            if codes != ["multiline_command_use_single_line_or_script"]:
                raise ValueError(f"Unexpected rejection feedback {codes}")
            results = [json.loads(m["text"]) for m in context["messages"] if m["kind"] == "tool_result"]
            if not results:
                return {"finish": "turn_tools", "calls": [
                    rpc["call"]("workspace.command", argv=["python3", "-c", "print(1)"], preview=False)
                ]}
            if results[-1].get("state") != "succeeded":
                raise ValueError("The single-line replacement failed")
        return super().answer(context)


def plan(source, original):
    def rule(script, stdout, baseline):
        return {"source_sequence": source, "baseline": baseline, "predicate": {
            "kind": "cli", "argv": ["python3", "-I", "-c", script],
            "directory": ".", "build": [], "exit_code": 0, "stdout": stdout}}

    checks = [
        rule("import csv,json,collections; c=collections.Counter(r['species'] for r in "
             "csv.DictReader(open('penguins.csv'))); print(json.load(open('answer.json')) == "
             "dict(counts=c,total=sum(c.values())))", "True\n", "fails"),
        rule("import hashlib; print(hashlib.sha256(open('penguins.csv','rb').read()).hexdigest())",
             original + "\n", "passes"),
    ]
    coverage = [{"requirement_id": f"r{i}", "requirement": name, "reference_sequence": source,
                 "reference": "User request", "rule_indices": [i]}
                for i, name in enumerate(["Exact species counts and total", "Preserve input bytes"])]
    return {"source_sequence": source, "rules": checks, "coverage": coverage}


def main():
    _, case = load_cases()["analysis-species"]
    original = digest((HERE / "inputs/penguins/penguins.csv").read_bytes()).split(":")[1]
    records = []
    for variant, expected in [("complete", "pass"), ("altered", "fail")]:
        with tempfile.TemporaryDirectory() as scratch:
            target = Path(scratch) / "target"
            work_target(target, case, variant)
            class Scenario(Recovery):
                scenario = variant

            result = replay(Path(scratch) / "run", None, {"case": case}, plan(2, original),
                            variant, target, scratch, handler=Scenario)
            with database(Path(scratch) / "run") as db:
                data, = db.execute("SELECT bytes FROM events JOIN payloads ON digest=payload_digest "
                                   "WHERE kind='request'").fetchone()
                qualification = json.loads(data)["qualification"]
                code = "task_review_probe_invalid" if variant == "complete" else "task_review_invalid_rules"
                if qualification != {"owner": "host", "attempts": 2, "first_failure": code}:
                    raise ValueError(qualification)
            if result["verdict"] != expected:
                raise ValueError(result)
            print(variant, result, flush=True)
            records.append(result)
    before, after = records
    if any(before[k] != after[k] for k in ("task", "contract", "probe_policy")) or before["evidence"] == after["evidence"]:
        raise ValueError("Expected the same plan and contract with distinct evidence")


if __name__ == "__main__":
    main()
