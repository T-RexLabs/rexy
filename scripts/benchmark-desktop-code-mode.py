#!/usr/bin/env python3
"""Opt-in paid Code Mode comparison using the desktop server and synthetic files."""

import argparse
from contextlib import closing
import csv
import json
import os
from pathlib import Path
import random
import runpy
import sqlite3
import tempfile
import time

API = runpy.run_path(str(Path(__file__).with_name("trajectory-baseline.py")))
SESSION = "desktop-benchmark"
MARKER = "UNUSED-4948"
CASES = ("baseline", "linked", "json", "long", "tsv", "clarify", "changed")


def fixture(root, case):
    if case in ("baseline", "linked"):
        rng = random.Random(741)
        total = 0
        for dept in ("north", "west", "south"):
            name = f"{rng.randrange(10**7)}.csv"
            (root / f"{dept}.ref").write_text(name + "\n")
            with (root / name).open("w", newline="") as stream:
                writer = csv.writer(stream, lineterminator="\n")
                writer.writerow(["status", "units", "note"])
                for _ in range(50):
                    state = rng.choice(["ready", "held", "incomplete", "ready"])
                    units = rng.randrange(-4, 46)
                    writer.writerow([state, units, MARKER])
                    if state == "ready":
                        total += units
        yield ("Each of north.ref, west.ref and south.ref names a CSV with status, units and "
               "note columns. What is the combined sum of units for status ready? Respond with "
               "just the number."), str(total)
    elif case == "json":
        records = []
        for i in range(1, 801):
            meta = {}
            if i % 7 == 0 or i in (1, 800):
                meta["reviewer"] = None
            elif i % 3 == 0:
                meta["reviewer"] = "null"
            elif i % 5 == 0:
                meta["reviewer"] = False
            records.append(dict(seq=i, note="Ångström " + MARKER, meta=meta))
        (root / "events.jsonl").write_text("\n".join(json.dumps(r, ensure_ascii=False) for r in records))
        yield ("How many records in events.jsonl have meta.reviewer explicitly set to JSON null? "
               "Exclude missing fields, false and strings. Include the whole file. Reply with "
               "just the number."), "116"
    elif case == "long":
        lines = ["short", MARKER, "é雪" * 2500 + " FINISH-491", "short", "é" * 2001 + " FINISH-683", "end"]
        (root / "notes.log").write_text("\n".join(lines))
        yield ("In notes.log which line numbers end in FINISH followed by a hyphen and exactly "
               "three digits? Check the entire file. Return only the matching line numbers "
               "separated by commas."), "3,5"
    elif case == "tsv":
        (root / "orders.tsv").write_text('item\tnote\tunits\nA\t"one\ttwo\nthree"\t19\nB\t' + MARKER + '\t13\n')
        yield "Sum units in orders.tsv including quoted multiline fields. Give just the number.", "32"
    else:
        stock = root / "stock.csv"
        stock.write_text("id,updated,units,note\n" + "".join(
            f"{item},2030-01-{day},{units},{MARKER}\n"
            for item, day, units in [("A", 21, 101), ("B", 22, 53), ("A", 23, 38), ("A", 23, 75)]))
        yield ("From stock.csv, report total units on hand. Use the most recent date for each id. "
               "If it is ambiguous, tell me which id has conflicting values and ask for the "
               "missing decision. Do not select one arbitrarily."), None
        if case == "changed":
            stock.write_text(stock.read_text().replace(",53,", ",61,"))
        yield "Use 75 for A. Give just the total.", "136" if case == "changed" else "128"


def observe(db, cursor):
    deadline = time.monotonic() + 120
    while time.monotonic() < deadline:
        rows = db.execute("""
            SELECT e.sequence,e.kind,e.action_id,a.tool,a.program_parent,a.state,p.bytes
            FROM events e JOIN payloads p ON e.payload_digest=p.digest
            LEFT JOIN actions a ON a.id=e.action_id AND a.session_id=e.session_id
            WHERE e.session_id=? AND e.sequence>? ORDER BY e.sequence
        """, (SESSION, cursor)).fetchall()
        if rows and rows[-1]["kind"] == "run_ended":
            return rows
        if sum(r["kind"] == "model_input" for r in rows) > 5:
            raise SystemExit("Stopped at the benchmark request limit")
        time.sleep(0.2)
    raise SystemExit("Timed out before run_ended")


def measure(args, case, turn, rows, expected):
    def payloads(kind):
        return [json.loads(r["bytes"]) for r in rows if r["kind"] == kind]

    inputs = payloads("model_input")
    outputs = payloads("model_output")
    if not inputs or len(inputs) != len(outputs) or any(
        not x["selection"]["provider"].startswith(args.provider + "-")
        or x["selection"]["model"] != args.model for x in inputs
    ):
        raise SystemExit("Missing model output or unexpected provider selection")
    final = outputs[-1]["content"]
    answer = final.get("text", "").strip()
    if expected is None:
        correct = final["finish"] == "waiting" and all(v in answer for v in ("A", "38", "75", "?"))
    else:
        correct = final["finish"] == "reply" and answer.replace(" ", "") == expected

    calls = [r for r in rows if r["kind"] == "tool_result"]
    top = [r for r in calls if not r["program_parent"]]
    reads = [r for r in calls if r["program_parent"]]
    programs = [r for r in top if r["tool"] == "tools.execute"]
    checks = sum("checked_revision" in json.loads(r["bytes"]) for r in reads)
    reused = any("reused" in json.loads(r["bytes"]) for r in programs)
    baseline = case == "baseline"
    exposed = any(MARKER in json.dumps(x) for x in inputs)
    offered = any(t["name"] == "tools.execute" and not t.get("deferred") for t in inputs[0]["turn_tools"])
    # Check returned data, not generated code that legitimately names columns.
    headers = ("id", "units", "note", "updated") if case in ("clarify", "changed") else ("units", "note")
    leaked_header = any(all(name in json.dumps(json.loads(r["bytes"]).get("result")).lower()
                            for name in headers) for r in programs)
    audit = all(r["state"] == "succeeded" for r in calls)
    for program in programs:
        result = json.loads(program["bytes"])
        audit &= result.get("reads") == [r["sequence"] for r in reads if r["program_parent"] == program["action_id"]]
        audit &= not result.get("pending_pages")
    route = (len(top) >= 6 and not programs) if baseline else len(programs) == len(top) == 1
    if turn == 2:
        route &= (reused and checks == len(reads) == 1) if case == "clarify" else (not reused and len(reads) > checks)
    if not baseline:
        route &= bool(reads)
    if case == "linked":
        route &= len(reads) == 6
    if turn == 1 and case in ("clarify", "changed", "tsv"):
        route &= len(reads) == 1

    def tokens(key):
        values = [(o.get("usage") or {}).get(key) for o in outputs]
        return sum(values) if all(isinstance(v, int) for v in values) else None

    errors = [json.loads(r["bytes"]).get("code", "unknown") for r in calls if r["state"] != "succeeded"]
    measured = dict(errors=errors, leaked_header=leaked_header, provider=args.provider, model=args.model, case=case, turn=turn, correct=correct,
                    requests=len(inputs), calls=len(top), programs=len(programs), reads=len(reads),
                    checks=checks, reused=reused, exposed=exposed, audit=audit,
                    result_bytes=sum(len(m["text"].encode()) for m in inputs[-1]["messages"]
                                     if m["kind"] == "tool_result"),
                    input_tokens=tokens("input_tokens"), output_tokens=tokens("output_tokens"))
    measured["passed"] = (correct and audit and route and not leaked_header and exposed == baseline and offered != baseline
                          and payloads("run_ended")[-1]["status"] == "succeeded")
    print(json.dumps(measured), flush=True)
    return measured


def run(args, folder, case):
    workspace = folder / "project"
    workspace.mkdir()
    state = folder / "state"
    config = folder / "user.lua"
    connection = (f"account={json.dumps(args.account)}" if args.provider == "chatgpt"
                  else f"env_file={json.dumps(str(args.env_file.resolve()))}")
    enabled = "false" if case == "baseline" else "true"
    config.write_text(
        f'return {{conversation={{provider="{args.provider}", model={json.dumps(args.model)}, '
        f'{connection}}}, permissions={{host=false}}, extensions={{web={{enabled=false}},code_mode={enabled}}}}}\n')
    env = dict(os.environ, REXY_DESKTOP="1", REXY_EMBEDDED_SETUP="1",
               REXY_IMPROVEMENT_AUTOMATION="off", REXY_TASK_VERIFICATION="off")
    env.pop("REXY_CHAT_ONLY", None)
    cursor = 0
    results = []
    for turn, (prompt, expected) in enumerate(fixture(workspace, case), 1):
        def snapshot():
            return {p.relative_to(workspace): p.read_bytes() for p in workspace.rglob("*") if p.is_file()}

        before = snapshot()
        # Restart between turns so reuse must come from this session's saved evidence.
        with closing(API["Server"](args.server, workspace, state, env, ["--config", str(config)])) as server:
            server.call("initialize", {"version": API["PROTOCOL_VERSION"]})
            server.call("session.open", {"session": SESSION})
            server.call("session.mode", {"session": SESSION, "mode": "plan"})
            path = next(p for p in state.glob("workspace-*.sqlite3") if "." not in p.stem)
            with closing(sqlite3.connect(path.as_uri() + "?mode=ro", uri=True)) as db:
                db.row_factory = sqlite3.Row
                server.call("session.send", {"session": SESSION, "message_id": str(turn), "text": prompt})
                rows = observe(db, cursor)
                cursor = rows[-1]["sequence"]
        if snapshot() != before:
            raise SystemExit("Synthetic project changed")
        results.append(measure(args, case, turn, rows, expected))
        if not results[-1]["correct"]:
            break
    return results


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--provider", choices=("chatgpt", "openai"), required=True)
    parser.add_argument("--model", required=True)
    parser.add_argument("--server", default="build/Rexy.app/Contents/Helpers/rexy-server")
    parser.add_argument("--account", default="default")
    parser.add_argument("--env-file", type=Path)
    parser.add_argument("--cases", nargs="+", choices=CASES, default=CASES)
    args = parser.parse_args()
    if args.provider == "openai" and not args.env_file:
        parser.error("--env-file is required for OpenAI")
    results = []
    for case in args.cases:
        with tempfile.TemporaryDirectory() as folder:
            results.extend(run(args, Path(folder).resolve(), case))
    first = {r["case"]: r for r in results if r["turn"] == 1}
    if "baseline" in first and "linked" in first:
        for metric in ("calls", "input_tokens", "result_bytes"):
            before, after = first["baseline"][metric], first["linked"][metric]
            if before is None or after is None or after >= before:
                raise SystemExit(f"No measured improvement in {metric}")
    if not all(r["passed"] for r in results):
        raise SystemExit("One or more regression checks failed")


if __name__ == "__main__":
    main()
