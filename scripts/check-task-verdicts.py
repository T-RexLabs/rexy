"""Compare the task checker with and without Bend on the same typed observations."""
import argparse
import hashlib
from itertools import product
import json
from pathlib import Path
import shutil
import subprocess
import tempfile


def digest(data):
    return "sha256:" + hashlib.sha256(data).hexdigest()


def request(expected, observed, verifier):
    evidence = {
        "schema": 1, "goal_id": 1, "contract_digest": "test-contract",
        "collector": {"id": "workspace-task-v1", "version": "1"},
        "action_ids": [], "observed_at_ms": 1,
        "body": {"state": "observed", "observation": {
            "evidence_schema": "workspace-task-v1", "source_revision": "fixture",
            "observations": {"expected": expected, "observed": observed},
        }},
    }
    return json.dumps({"schema": 1, "verifier_digest": verifier, "evidence": evidence,
                       "evidence_digest": digest(json.dumps(evidence).encode())}).encode()


def compare(wrapper, child):
    verifier = digest(wrapper.read_bytes())
    artifact = digest(child.read_bytes())
    with tempfile.TemporaryDirectory() as tmp:
        rust = Path(tmp) / "rust"
        bend = Path(tmp) / "bend"
        rust.mkdir()
        bend.mkdir()
        shutil.copy2(child, bend / "task-bend")

        def check(expected, observed, verdict):
            data = request(expected, observed, verifier)
            for work in (rust, bend):
                result = subprocess.run([wrapper], cwd=work, input=data, capture_output=True,
                                        env={"REXY_CHECK_REPORT": "1"}, check=True, timeout=10)
                report = json.loads(result.stdout)
                if verdict == "needs_review":
                    want = {"engine": "skipped"}
                elif work == rust:
                    want = {"engine": "rust", "verdict": verdict}
                else:
                    want = {"engine": "bend", "verdict": verdict, "artifact_digest": artifact}
                if report["checker"] != want or report["certificate"]["verdict"] != verdict:
                    raise ValueError(f"{expected=} {observed=} {want=} {report=}")

        for pattern in patterns():
            expected = [status(i) for i in range(len(pattern))]
            observed = [status(i + 10 * bit) for i, bit in enumerate(pattern)]
            check(expected, observed, "fail" if any(pattern) else "pass")
        check([], [], "needs_review")
        check([status(0)], [], "needs_review")
        check([status(0)], [{"kind": "file", "digest": "abc"}], "needs_review")
        check([status(0)], [{"kind": "build_failed", "diagnostic": "error"}], "fail")
        output = {"kind": "process", "exit_code": 0, "stdout": "a\0b"}
        check([output], [output], "pass")
        check([output], [dict(output, stdout="a\0c")], "fail")
    print("Rust and Bend reports agree with the expected verdicts for 510 patterns and 6 edge cases.")


def status(code):
    return {"kind": "status", "exit_code": code}


def patterns():
    for width in range(1, 9):
        yield from product((0, 1), repeat=width)


def check_child(child):
    def run(args, verdict):
        result = subprocess.run([child, *args], capture_output=True, check=True, timeout=10)
        if result.stdout != (verdict + "\n").encode():
            raise ValueError(f"{args=} {verdict=} {result.stdout=}")

    tokens = [digest(str(i).encode())[7:] for i in range(18)]
    run([], "needs_review")
    run([tokens[0]], "needs_review")
    for pattern in patterns():
        args = [tokens[n] for i, bit in enumerate(pattern) for n in (i, i + 10 * bit)]
        run(args, "fail" if any(pattern) else "pass")
        if len(pattern) < 8:
            run(args + [tokens[len(pattern)]], "needs_review")
    print("Bend returned the expected verdict for 510 complete and 256 incomplete cases.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("child", type=Path)
    parser.add_argument("--wrapper", type=Path)
    args = parser.parse_args()
    check_child(args.child.resolve(strict=True))
    if args.wrapper:
        compare(args.wrapper.resolve(strict=True), args.child.resolve(strict=True))
