#!/usr/bin/env python3
"""Run one paid, isolated Rexy investigation through a selected live provider."""

import argparse
from contextlib import closing
import json
import os
from pathlib import Path
import runpy
import sqlite3
import tempfile
import time

server_api = runpy.run_path(str(Path(__file__).with_name("trajectory-baseline.py")))
SESSION = "program-check"
MARKER = "discard-this-line-1729"
PROMPT = """Diagnose the bug in the Python function named in entry.txt.
Start with the tool call. Skip progress messages and give the diagnosis after reading.
If tools_execute is offered, use one Lua program. Use rexy.lines('entry.txt')
to get the filename and rexy.lines({filename,'test_'..filename}) to read both
files in parallel. In Lua, select and return only the return and assert lines.
If tools_execute is unavailable, inspect those files with workspace_read.
Report the exact failing input, expected and actual numeric results.
Do not edit files or run commands."""


def history(db):
    parent = "a.program_parent" if db.execute("PRAGMA user_version").fetchone()[0] >= 37 else "NULL"
    return db.execute(f"""
        SELECT e.sequence,e.kind,e.at_ms,a.tool,{parent} AS program_parent,a.state,p.bytes
        FROM events e JOIN payloads p ON e.payload_digest=p.digest
        LEFT JOIN actions a ON a.id=e.action_id
        WHERE e.session_id=? ORDER BY e.sequence
    """, (SESSION,)).fetchall()


def check(rows, args):
    events = [row for row in rows if row["kind"] == "tool_result"]
    reads = [row for row in events if row["program_parent"]]
    inputs = [json.loads(row["bytes"]) for row in rows if row["kind"] == "model_input"]
    outputs = [json.loads(row["bytes"]) for row in rows if row["kind"] == "model_output"]
    programs = [row for row in events if row["tool"] == "tools.execute"]
    print("Provider", inputs[0]["selection"]["provider"].split(":")[0] if inputs else "none")
    if not inputs or not all(item["selection"]["provider"].startswith(args.provider + "-")
                             and item["selection"]["model"] == args.model for item in inputs):
        raise SystemExit("Unexpected provider or model")
    offered = [t["name"] for t in inputs[0]["turn_tools"] if not t.get("deferred")]
    print("Offered", offered)
    print("Finish", [out["content"]["finish"] for out in outputs])
    for out in outputs:
        if out["content"]["finish"] == "waiting":
            print("Waiting", out["content"].get("text"))
    print("Outputs", len(outputs), "elapsed ms", rows[-1]["at_ms"] - rows[0]["at_ms"])
    print("Tokens", {key: sum((out.get("usage") or {}).get(key, 0) or 0 for out in outputs)
                     for key in ("input_tokens", "output_tokens", "cached_input_tokens")})
    print("Tool results", [(row["sequence"], row["tool"], row["state"]) for row in events])
    if events:
        print("First result ms", events[0]["at_ms"] - rows[0]["at_ms"])
    print("Programs", [json.loads(row["bytes"]) for row in rows
                       if row["kind"] == "tool_intent" and row["tool"] == "tools.execute"])
    print("Program results", [json.loads(row["bytes"]) for row in programs])
    for row in rows:
        if row["kind"] in ("run_suspended", "tool_rejected"):
            print(row["kind"], row["bytes"].decode()[:250])
    replies = [out["content"]["text"] for out in outputs if out["content"]["finish"] == "reply"]
    print("Reply", replies[-1] if replies else "none")
    if not replies or not all(n in replies[-1] for n in ("17", "23", "40", "39")):
        raise SystemExit("Incorrect or missing diagnosis")
    if rows[-1]["kind"] != "run_ended" or json.loads(rows[-1]["bytes"])["status"] != "succeeded":
        raise SystemExit("Run did not succeed")
    if args.baseline:
        if programs or "tools.execute" in offered:
            raise SystemExit("Baseline unexpectedly used programs")
        return
    if len(programs) != 1 or programs[0]["state"] != "succeeded" or len(reads) != 3:
        raise SystemExit("Expected one program with three reads")
    selected = json.loads(programs[0]["bytes"])
    if len(events) != 4 or len(outputs) != 2 or len(inputs) != 2:
        raise SystemExit("Expected only one program turn followed by a reply")
    if not all(row["state"] == "succeeded" and row["tool"] == "workspace.read" for row in reads):
        raise SystemExit("Expected successful workspace reads")
    if not all(text in json.dumps(selected["result"]) for text in ("a + b - 1", "total(17, 23)")):
        raise SystemExit("Missing selected source or test")
    if selected["reads"] != [row["sequence"] for row in reads]:
        raise SystemExit("Incorrect evidence references")
    nested = [row["kind"] for row in rows if row["program_parent"]]
    if nested != ["tool_intent", "tool_result", "tool_intent", "tool_intent", "tool_result", "tool_result"]:
        raise SystemExit("Missing dependent or parallel reads")
    if any(MARKER in json.dumps(item) for item in inputs):
        raise SystemExit("Intermediate output appeared in a model input")
    if not any(MARKER in row["bytes"].decode() for row in reads):
        raise SystemExit("Missing raw audit evidence")


def run(args, root):
    workspace = root / "project"
    workspace.mkdir()
    (workspace / "entry.txt").write_text("ledger.py\n")
    (workspace / "ledger.py").write_text(f"# {MARKER}\ndef total(a, b):\n    return a + b - 1\n")
    (workspace / "test_ledger.py").write_text("from ledger import total\nassert total(17, 23) == 40\n")
    state = root / "state"
    config = root / "user.lua"
    connection = (f'account={json.dumps(args.account)}' if args.provider == "chatgpt"
                  else f'env_file={json.dumps(str(args.env_file.resolve()))}')
    config.write_text(
        f'return {{conversation={{provider="{args.provider}", model={json.dumps(args.model)}, '
        f'{connection}}}, permissions={{host=false}}, extensions={{web={{enabled=false}}}}}}\n')
    env = dict(os.environ, REXY_IMPROVEMENT_AUTOMATION="off", REXY_TASK_VERIFICATION="off")
    server = server_api["Server"](args.server, workspace, state, env, ["--config", str(config)])
    try:
        info = server.call("initialize", {"version": server_api["PROTOCOL_VERSION"]})
        print(args.provider, info["model"], flush=True)
        server.call("session.open", {"session": SESSION})
        server.call("session.mode", {"session": SESSION, "mode": "read_only"})
        db_path = next(p for p in state.glob("workspace-*.sqlite3") if "." not in p.stem)
        with closing(sqlite3.connect(db_path.as_uri() + "?mode=ro", uri=True)) as db:
            db.row_factory = sqlite3.Row
            server.call("session.send", {"session": SESSION, "message_id": "one", "text": PROMPT})
            deadline = time.monotonic() + 150
            while time.monotonic() < deadline:
                rows = history(db)
                if rows and (rows[-1]["kind"] == "run_ended" or
                             sum(r["kind"] == "model_input" for r in rows) > 5):
                    break
                time.sleep(0.25)
            check(rows, args)
    finally:
        server.close()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--provider", choices=("chatgpt", "openai"), required=True)
    parser.add_argument("--model", required=True)
    parser.add_argument("--server", default="target/debug/rexy-server")
    parser.add_argument("--account", default="default")
    parser.add_argument("--env-file", type=Path)
    parser.add_argument("--baseline", action="store_true")
    args = parser.parse_args()
    if args.provider == "openai" and not args.env_file:
        parser.error("--env-file is required for OpenAI")
    with tempfile.TemporaryDirectory() as folder:
        run(args, Path(folder))
