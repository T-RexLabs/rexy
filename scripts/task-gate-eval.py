#!/usr/bin/env python3
"""Measure how often Rexy's task verdicts agree with hidden host checks.

A suite names a repository revision and a list of requests. Each request has
host checks that the model never sees. `run` sends the requests to a fresh
Rexy session in one clone, then scores it. `score` re-opens an existing
workspace and state directory and scores the session already recorded there.

The score compares Rexy's final task state for each request with the host
checks run on the final workspace:

    agree_verified   the work is correct and Rexy verified it
    agree_failed     the work is wrong and Rexy reported a failure
    false_failure    the work is correct but Rexy reported a failure
    false_pass       the work is wrong but Rexy verified it
    needs_review     the evidence could not establish an outcome
    rejected         qualification ended without a certificate
    incomplete       work or verification is still in progress
    unverified       Rexy continued without a verdict
    dropped          Rexy recorded no task for the request

The model provider comes from Rexy's normal configuration, for example a
scratch XDG_CONFIG_HOME. The suite's own test command is reported separately.
Rexy keys its state to the workspace path, so `score` needs the workspace at
the path where the session ran.

usage:
  task-gate-eval.py run SUITE SERVER OUT_DIR [--source PATH] [--timeout S]
  task-gate-eval.py score SUITE SERVER WORKSPACE STATE_DIR [--session NAME]
"""

import argparse
import json
import os
import sqlite3
import subprocess
import sys
import time
from pathlib import Path

PROTOCOL_VERSION = 7
CHECK_TIMEOUT_S = 120
QUIET_AFTER_RUN_S = 20
QUIET_AFTER_LAST_S = 45


class Server:
    """One rexy-server process spoken to over newline-delimited JSON-RPC."""

    def __init__(self, executable, workspace, state):
        self.process = subprocess.Popen(
            [executable, "--workspace", str(workspace), "--state-dir", str(state)],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
        )
        self.counter = 0

    def call(self, method, params, *, optional=False):
        self.counter += 1
        frame = {"jsonrpc": "2.0", "id": self.counter, "method": method, "params": params}
        self.process.stdin.write((json.dumps(frame) + "\n").encode())
        self.process.stdin.flush()
        while True:
            line = self.process.stdout.readline()
            if not line:
                raise SystemExit("rexy-server closed the transport")
            reply = json.loads(line)
            if reply.get("id") != self.counter:
                continue
            if "error" in reply:
                if optional:
                    return None
                raise SystemExit(f"{method}: {reply['error']}")
            return reply["result"]

    def close(self):
        self.process.terminate()
        self.process.wait(timeout=30)


def read_suite(path):
    suite = json.loads(Path(path).read_text())
    if suite.get("schema") != 1 or not suite.get("cases"):
        raise SystemExit("unsupported suite")
    return suite


def environment(suite, workspace):
    env = dict(os.environ)
    for name, value in suite.get("environment", {}).items():
        env[name] = value.replace("{workspace}", str(workspace))
    return env


def run_check(check, workspace, env):
    """Runs one host check and returns a failure description, or None."""
    try:
        result = subprocess.run(
            check["argv"], cwd=workspace, env=env, capture_output=True,
            text=True, timeout=CHECK_TIMEOUT_S,
        )
    except subprocess.TimeoutExpired:
        return f"{check['argv'][0]}: timed out"
    expected = {key: check[key] for key in ("exit_code", "stdout", "stderr") if key in check}
    observed = {"exit_code": result.returncode, "stdout": result.stdout, "stderr": result.stderr}
    differs = [key for key, value in expected.items() if observed[key] != value]
    if not differs:
        return None
    shown = {key: observed[key][-300:] if isinstance(observed[key], str) else observed[key]
             for key in differs}
    return f"expected {json.dumps({k: expected[k] for k in differs})}, observed {json.dumps(shown)}"


def history(server, session):
    """Returns the user events and task updates recorded in a session."""
    cursor, users, tasks = 0, [], []
    while True:
        page = server.call("session.events", {"session": session, "after": cursor})
        users += [event for event in page["events"] if event.get("kind") == "user"]
        tasks += [event["update"] for event in page.get("task_events", [])]
        cursor = page["through"]
        if not page["more"]:
            return users, tasks, page


FINAL_STATES = ("verified", "failed", "needs_review", "unverified")


def settle(server, session, prompt, cursor, deadline):
    """Waits until the request's task has a final state and the session is quiet.

    A failed attempt is usually followed by a repair, so a final state counts
    only after QUIET_AFTER_RUN_S without new events. A request that never gets
    a task settles after a reply or suspension and a longer quiet period.
    """
    source, state, replied, quiet_since = None, None, False, time.time()
    while time.time() < deadline:
        page = server.call("session.events", {"session": session, "after": cursor})
        for event in page["events"]:
            quiet_since = time.time()
            if event.get("kind") == "user" and event.get("text") == prompt:
                source = event["sequence"]
            replied |= event.get("kind") in ("assistant", "suspended")
        for update in (event["update"] for event in page.get("task_events", [])):
            quiet_since = time.time()
            if update["source_sequence"] == source:
                state = update["state"]
        cursor = page["through"]
        if page["more"]:
            continue
        quiet = time.time() - quiet_since
        if not page.get("draft") and (
            (state in FINAL_STATES and quiet > QUIET_AFTER_RUN_S)
            or (state is None and replied and quiet > QUIET_AFTER_LAST_S)
        ):
            return cursor
        time.sleep(1)
    raise SystemExit("timed out waiting for Rexy")


def worker_tokens(state):
    """Sums the provider usage the session recorded for its own model turns."""
    totals = {"input_tokens": 0, "output_tokens": 0, "model_calls": 0}
    for database in sorted(Path(state).glob("workspace-*.sqlite3")):
        if not database.name.removeprefix("workspace-").removesuffix(".sqlite3").isalnum():
            continue
        connection = sqlite3.connect(f"file:{database}?mode=ro", uri=True)
        rows = connection.execute(
            "SELECT CAST(p.bytes AS TEXT) FROM events e JOIN payloads p "
            "ON p.digest = e.payload_digest WHERE e.kind = 'model_output'"
        )
        for (payload,) in rows:
            usage = json.loads(payload).get("usage", {})
            totals["input_tokens"] += usage.get("input_tokens", 0)
            totals["output_tokens"] += usage.get("output_tokens", 0)
            totals["model_calls"] += 1
        connection.close()
    return totals


def rejections(state, source):
    """Lists the task proposal rejections recorded for one request."""
    found = []
    for database in sorted(Path(state).glob("workspace-*.sqlite3")):
        if not database.name.removeprefix("workspace-").removesuffix(".sqlite3").isalnum():
            continue
        connection = sqlite3.connect(f"file:{database}?mode=ro", uri=True)
        rows = connection.execute(
            "SELECT CAST(p.bytes AS TEXT) FROM events e JOIN payloads p "
            "ON p.digest = e.payload_digest WHERE e.kind = 'goal_proposal_rejected' "
            "ORDER BY e.sequence"
        )
        for (payload,) in rows:
            record = json.loads(payload)
            if record.get("source_sequence") == source:
                found.append({"code": record.get("code"), "detail": record.get("detail")})
        connection.close()
    return found


def category(truth, state, *, certified=True):
    if state is None:
        return "dropped"
    if state in ("unverified", "needs_review"):
        return state
    if state == "failed" and not certified:
        return "rejected"
    if state not in ("verified", "failed") or not certified:
        return "incomplete"
    if truth is None:
        return "unknown"
    if state == "verified":
        return "agree_verified" if truth else "false_pass"
    return "false_failure" if truth else "agree_failed"


def assessment(server, session):
    """Use the same read-only completed-request assessment as /train."""
    result = server.call("workspace.improvements",
                         {"session": session, "request": {"action": "training_list"}},
                         optional=True)
    return result.get("session_assessment") if result else None


def score(suite, server, session, workspace, state, assessments=None):
    users, tasks, _ = history(server, session)
    assessments = dict(assessments or {})
    latest = assessment(server, session)
    if latest:
        assessments[latest["source_sequence"]] = latest
    env = environment(suite, workspace)
    cases = []
    for case in suite["cases"]:
        user = next((event for event in users if event.get("text") == case["prompt"]), None)
        updates = [update for update in tasks
                   if user is not None and update["source_sequence"] == user["sequence"]]
        final = updates[-1] if updates else None
        failures = [failure for failure in (run_check(check, workspace, env)
                                            for check in case["checks"]) if failure]
        rexy = final["state"] if final else None
        cases.append({
            "name": case["name"],
            "correct": not failures,
            "rexy": rexy,
            "attempt": final.get("attempt") if final else None,
            "diagnostic": final.get("diagnostic") if final else None,
            "category": category(not failures, rexy, certified=bool(final and final.get("observation_digest"))),
            "failures": failures,
            "conditions": [condition["condition"] for condition in final["conditions"]]
            if final else [],
            "rejections": rejections(state, user["sequence"]) if user else [],
            "trajectory": assessments.get(user["sequence"]) if user else None,
        })
    suite_failures = [failure for failure in (run_check(check, workspace, env)
                                              for check in suite.get("suite", [])) if failure]
    counts = {}
    for case in cases:
        counts[case["category"]] = counts.get(case["category"], 0) + 1
    agreed = counts.get("agree_verified", 0) + counts.get("agree_failed", 0)
    return {
        "suite": suite["name"],
        "cases": cases,
        "counts": counts,
        "agreement": f"{agreed}/{len(cases)}",
        "project_tests_pass": not suite_failures,
        "project_test_failures": suite_failures,
        "worker_usage": worker_tokens(state),
    }


def clone(suite, source, workspace):
    subprocess.run(["git", "clone", "-q", source or suite["repository"], str(workspace)],
                   check=True)
    subprocess.run(["git", "-C", str(workspace), "checkout", "-q", suite["revision"]],
                   check=True)


def print_report(report):
    for case in report["cases"]:
        print(f"{case['category']:15} {case['name']:18} rexy={case['rexy']} "
              f"attempt={case['attempt']} correct={case['correct']}")
        trajectory = case.get("trajectory")
        if trajectory:
            print(f"                first applied edit: {trajectory['first_applied_edit_ms']} ms; "
                  f"elapsed: {trajectory['elapsed_ms']} ms; model responses: {trajectory['model_calls']}")
            if trajectory.get("first_failure"):
                failure = trajectory["first_failure"]
                print(f"                first recorded failure: {failure['code']} (event {failure['sequence']})")
        for failure in case["failures"]:
            print(f"{'':15} host check: {failure}")
        for rejection in case["rejections"]:
            detail = f": {rejection['detail'][:160]}" if rejection["detail"] else ""
            print(f"{'':15} rejected {rejection['code']}{detail}")
    print(f"agreement {report['agreement']} · project tests pass: "
          f"{report['project_tests_pass']} · worker usage: {report['worker_usage']}")


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    commands = parser.add_subparsers(dest="command", required=True)
    run = commands.add_parser("run")
    run.add_argument("suite")
    run.add_argument("server")
    run.add_argument("out_dir")
    run.add_argument("--source", help="clone this local repository instead of the suite URL")
    run.add_argument("--timeout", type=float, default=1200, help="seconds per request")
    existing = commands.add_parser("score")
    existing.add_argument("suite")
    existing.add_argument("server")
    existing.add_argument("workspace")
    existing.add_argument("state_dir")
    existing.add_argument("--session", default="eval")
    args = parser.parse_args()
    suite = read_suite(args.suite)

    if args.command == "run":
        out = Path(args.out_dir).resolve()
        out.mkdir(parents=True, exist_ok=False)
        workspace, state, session = out / "workspace", out / "state", "eval"
        clone(suite, args.source, workspace)
        server = Server(args.server, workspace, state)
        server.call("initialize", {"version": PROTOCOL_VERSION})
        server.call("session.open", {"session": session})
        enabled = server.call("session.verification", {"session": session, "enabled": True})
        if not enabled["enabled"]:
            server.close()
            raise SystemExit("Independent verification is disabled")
        cursor, assessments = 0, {}
        for index, case in enumerate(suite["cases"]):
            started = time.time()
            server.call("session.send", {"session": session, "message_id": f"case{index}",
                                         "text": case["prompt"]})
            cursor = settle(server, session, case["prompt"], cursor, started + args.timeout)
            observed = assessment(server, session)
            if observed:
                assessments[observed["source_sequence"]] = observed
            print(f"{case['name']}: settled after {time.time() - started:.0f}s", flush=True)
    else:
        workspace, state, session = Path(args.workspace).resolve(), Path(args.state_dir), args.session
        server = Server(args.server, workspace, state)
        server.call("initialize", {"version": PROTOCOL_VERSION})
        server.call("session.open", {"session": session})
        assessments = {}

    report = score(suite, server, session, workspace, state, assessments)
    server.close()
    print_report(report)
    if args.command == "run":
        (Path(args.out_dir) / "report.json").write_text(json.dumps(report, indent=2) + "\n")


if __name__ == "__main__":
    sys.exit(main())
