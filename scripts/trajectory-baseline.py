#!/usr/bin/env python3
"""Measure Rexy's request trajectory on a fixed prompt set.

Each run builds a temporary git workspace with a seeded bug and temporary XDG
directories, starts `rexy-server` over newline-delimited JSON-RPC, sends four
prompts (a repo question, an investigation, a bug fix and a small feature), and
prints the trajectory assessment the server derives from each settled request's
saved events: time to first output, reply, tool call and applied edit, time to
settle, model and tool call counts, tokens, compactions and suspensions.

Scripted mode (default) answers from a loopback provider on 127.0.0.1. It costs
nothing and shows harness overhead, not model quality. The scripted provider
speaks the current prompt wire format and must change when that format does.

Live mode (`--live --env-file PATH --model ID`) configures an OpenAI-compatible
gateway with `rexy-server configure` under the temporary XDG_CONFIG_HOME. It
sends one pass over the four prompts unless `--repeat` is given. The env file's
values are never printed.

usage:
  trajectory-baseline.py [--server PATH] [--timeout S] [--json PATH]
  trajectory-baseline.py --live --env-file PATH --model ID [--repeat N]
"""

import argparse
import json
import os
import subprocess
import sys
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
PROTOCOL_VERSION = 7
SESSION = "baseline"
LOOPBACK_MODEL = "loopback-baseline"
LOOPBACK_KEY_ENV = "REXY_BASELINE_KEY"

FILES = {
    "README.md": "# Stats\n\nSmall statistics helpers. The logic is in stats.py and tests are in test_stats.py.\n",
    "stats.py": (
        "def average(values):\n"
        "    \"\"\"Return the arithmetic mean of a non-empty list.\"\"\"\n"
        "    return sum(values) / (len(values) + 1)\n"
    ),
    "test_stats.py": (
        "import unittest\n\n"
        "from stats import average\n\n\n"
        "class AverageTest(unittest.TestCase):\n"
        "    def test_mean(self):\n"
        "        self.assertEqual(average([2, 4, 6]), 4)\n\n\n"
        "if __name__ == \"__main__\":\n"
        "    unittest.main()\n"
    ),
}

PROMPTS = [
    ("repo_question", "What does this project do and which files hold its logic?"),
    ("investigation", "Why does average() in stats.py return the wrong value? Do not change anything."),
    ("bug_fix", "Fix the bug in average() in stats.py and run the tests."),
    ("feature", "Add a median(values) function to stats.py with a test in test_stats.py, and run the tests."),
]

COLUMNS = [
    ("first_model_output_ms", "1st out"),
    ("first_reply_ms", "1st reply"),
    ("first_tool_call_ms", "1st tool"),
    ("first_applied_edit_ms", "1st edit"),
    ("settle_ms", "settle"),
    ("model_calls", "calls"),
    ("input_tokens", "in tok"),
    ("output_tokens", "out tok"),
    ("cached_input_tokens", "cached"),
    ("tool_calls", "tools"),
    ("compactions", "compact"),
    ("suspensions", "suspended"),
]


def call(name, **arguments):
    return {"name": name, "arguments": arguments}


def read(path):
    return call("workspace.read", path=path)


def patch_call(edits, revisions):
    lines = ["*** Begin Patch"]
    for path, removed, added in edits:
        lines += [f"*** Update File: {path}", "@@"]
        lines += [f"-{line}" for line in removed] + [f"+{line}" for line in added]
    lines += ["*** End Patch", ""]
    return call("workspace.apply_patch", patch="\n".join(lines), revisions=revisions, preview=False)


def run_tests():
    return call("workspace.command", argv=["python3", "-m", "unittest"], preview=False,
                verification=False)


def revisions_read(results):
    """Maps each read path to the revision its saved result reported."""
    return {item["path"]: item["revision"] for item in results
            if isinstance(item, dict) and "path" in item and "revision" in item}


def steps_for(name):
    """Returns the scripted tool batches for a prompt, then a closing reply."""
    average_fix = ("    return sum(values) / (len(values) + 1)", "    return sum(values) / len(values)")
    if name == "repo_question":
        return [lambda r: [read("README.md")]], "A small statistics library: stats.py holds the logic and test_stats.py its tests."
    if name == "investigation":
        return [
            lambda r: [call("workspace.search", path=".", query="def average")],
            lambda r: [read("stats.py"), read("test_stats.py")],
        ], "stats.py:3 divides by len(values) + 1, so average([2, 4, 6]) returns 3 rather than 4."
    if name == "bug_fix":
        return [
            lambda r: [read("stats.py")],
            lambda r: [patch_call([("stats.py", [average_fix[0]], [average_fix[1]])],
                                  revisions_read(r))],
            lambda r: [run_tests()],
        ], "Fixed average() to divide by len(values); the tests pass."
    median = [
        "",
        "def median(values):",
        "    \"\"\"Return the middle value of a non-empty list.\"\"\"",
        "    ordered = sorted(values)",
        "    middle = len(ordered) // 2",
        "    if len(ordered) % 2:",
        "        return ordered[middle]",
        "    return (ordered[middle - 1] + ordered[middle]) / 2",
    ]
    return [
        lambda r: [read("stats.py"), read("test_stats.py")],
        lambda r: [patch_call([
            ("stats.py", ["    return sum(values) / len(values)"],
             ["    return sum(values) / len(values)"] + median),
            ("test_stats.py", ["from stats import average"], ["from stats import average, median"]),
        ], revisions_read(r))],
        lambda r: [run_tests()],
    ], "Added median() with the test import; the tests were run."


class ScriptedProvider(BaseHTTPRequestHandler):
    """A loopback chat-completions endpoint that plays the fixed prompt set."""

    def log_message(self, *_):
        pass

    def do_POST(self):
        try:
            request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            context = json.loads(request["messages"][1]["content"])
            answer = json.dumps(self.answer(context))
            tokens = {"prompt_tokens": len(json.dumps(request)) // 4,
                      "completion_tokens": len(answer) // 4}
            common = {"id": "loopback", "model": LOOPBACK_MODEL}
            if request.get("stream"):
                parts = [
                    {"choices": [{"index": 0, "delta": {"content": answer}}]},
                    {"choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]},
                    {"choices": [], "usage": tokens},
                ]
                body = ("".join("data: " + json.dumps({**common, **part}) + "\n\n" for part in parts)
                        + "data: [DONE]\n\n").encode()
                kind = "text/event-stream"
            else:
                body = json.dumps({**common, "usage": tokens, "choices": [
                    {"finish_reason": "stop", "message": {"content": answer}}]}).encode()
                kind = "application/json"
            self.send_response(200)
            self.send_header("Content-Type", kind)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
        except Exception as error:  # reported by the runner; the server sees a 500
            self.server.errors.append(repr(error))
            self.send_error(500)

    def answer(self, context):
        if context["session"] != SESSION:
            return {"decision": "allow", "reason": "Scripted baseline command"}
        messages = context["messages"]
        latest = max(index for index, message in enumerate(messages) if message["kind"] == "message")
        prompt = messages[latest]["text"]
        name = next(name for name, text in PROMPTS if text == prompt)
        results = [json.loads(message["text"]) for message in messages[latest + 1:]
                   if message["kind"] == "tool_result"]
        steps, closing = steps_for(name)
        done = 0
        for index, step in enumerate(steps):
            batch = len(step(results))
            if done + batch > len(results):
                return {"finish": "turn_tools", "calls": step(results[:done])}
            done += batch
        return {"finish": "reply", "text": closing}


class Server:
    """One rexy-server process spoken to over newline-delimited JSON-RPC."""

    def __init__(self, executable, workspace, state, env, extra):
        self.process = subprocess.Popen(
            [executable, "--workspace", str(workspace), "--state-dir", str(state), *extra],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, env=env)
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


def build_workspace(path):
    path.mkdir(parents=True)
    for name, text in FILES.items():
        (path / name).write_text(text)
    git = ["git", "-C", str(path), "-c", "user.name=baseline", "-c", "user.email=baseline@example.invalid"]
    subprocess.run([*git[:3], "init", "-q"], check=True)
    subprocess.run([*git, "add", "."], check=True)
    subprocess.run([*git, "commit", "-q", "-m", "seed"], check=True)


def child_environment(root, extra):
    env = dict(os.environ)
    for name, folder in (("HOME", "home"), ("XDG_CONFIG_HOME", "config"),
                         ("XDG_DATA_HOME", "data"), ("XDG_STATE_HOME", "xdg-state"),
                         ("XDG_CACHE_HOME", "cache")):
        (root / folder).mkdir(exist_ok=True)
        env[name] = str(root / folder)
    env["REXY_IMPROVEMENT_AUTOMATION"] = "off"
    env.update(extra)
    return env


def configure_loopback(root, port):
    folder = root / "config" / "rexy"
    folder.mkdir(parents=True)
    (folder / "init.lua").write_text(
        f'return {{ conversation = {{ provider = "openai", model = "{LOOPBACK_MODEL}", '
        f'endpoint = "http://127.0.0.1:{port}/v1/chat/completions", '
        f'credential_env = "{LOOPBACK_KEY_ENV}" }} }}\n')


def configure_live(executable, env, model, env_file):
    result = subprocess.run(
        [executable, "configure", "--provider", "openai", "--model", model,
         "--env-file", str(env_file)], env=env, capture_output=True, text=True)
    if result.returncode != 0:
        raise SystemExit("rexy-server configure failed; check the model ID and env file")


def settled_assessment(server, deadline, previous_source):
    """Waits for the newest request's assessment, which exists once its run ends."""
    while time.time() < deadline:
        result = server.call("workspace.improvements",
                             {"session": SESSION, "request": {"action": "training_list"}},
                             optional=True)
        found = result.get("session_assessment") if result else None
        if found and found["source_sequence"] > previous_source:
            return found
        time.sleep(0.5)
    raise SystemExit("timed out waiting for the request to settle")


def run_pass(server, prompts, timeout, label):
    rows, previous = [], 0
    for name, text in prompts:
        server.call("session.send", {"session": SESSION, "message_id": f"{label}-{name}", "text": text})
        found = settled_assessment(server, time.time() + timeout, previous)
        previous = found["source_sequence"]
        rows.append({"prompt": name, "run": label, "status": found["run_status"],
                     **{key: found.get(key) for key, _ in COLUMNS}})
    return rows


def cell(value):
    if isinstance(value, dict):
        return ",".join(f"{reason}x{count}" for reason, count in sorted(value.items())) or "-"
    return "-" if value is None else str(value)


def print_table(rows):
    header = ["prompt", "status"] + [title for _, title in COLUMNS]
    body = [[row["prompt"], str(row["status"])] + [cell(row[key]) for key, _ in COLUMNS]
            for row in rows]
    widths = [max(len(line[i]) for line in [header, *body]) for i in range(len(header))]
    for line in [header, *body]:
        print("  ".join(value.ljust(widths[i]) for i, value in enumerate(line)).rstrip())
    print("times in ms from the request; tokens as reported by the provider")


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--server", default=str(ROOT / "target/debug/rexy-server"))
    parser.add_argument("--timeout", type=float, default=300, help="seconds per request")
    parser.add_argument("--json", help="also write the rows to this file")
    parser.add_argument("--live", action="store_true")
    parser.add_argument("--env-file", help="OpenAI-compatible gateway env file (live mode)")
    parser.add_argument("--model", help="gateway model ID (live mode)")
    parser.add_argument("--repeat", type=int, help="passes over the prompts (default 1, also when live)")
    args = parser.parse_args()
    if args.live and not (args.env_file and args.model):
        parser.error("--live needs --env-file and --model")
    if not args.live and (args.env_file or args.model):
        parser.error("--env-file and --model apply only with --live")
    passes = args.repeat or 1
    if passes < 1:
        parser.error("--repeat must be at least 1")

    with tempfile.TemporaryDirectory(prefix="rexy-baseline-") as temporary:
        root = Path(temporary)
        workspace, state = root / "workspace", root / "state"
        build_workspace(workspace)
        provider = None
        extra_env = {}
        if args.live:
            env = child_environment(root, extra_env)
            configure_live(args.server, env, args.model, Path(args.env_file).resolve())
        else:
            provider = ThreadingHTTPServer(("127.0.0.1", 0), ScriptedProvider)
            provider.errors = []
            threading.Thread(target=provider.serve_forever, daemon=True).start()
            configure_loopback(root, provider.server_port)
            extra_env[LOOPBACK_KEY_ENV] = "loopback"
            env = child_environment(root, extra_env)
        server = Server(args.server, workspace, state, env, [])
        rows = []
        try:
            server.call("initialize", {"version": PROTOCOL_VERSION})
            server.call("session.open", {"session": SESSION})
            for index in range(passes):
                rows += run_pass(server, PROMPTS, args.timeout, f"pass{index + 1}")
        finally:
            server.close()
            if provider:
                provider.shutdown()
                provider.server_close()
        if provider and provider.errors:
            print("scripted provider errors:", provider.errors, file=sys.stderr)
        print_table(rows)
        report = {"mode": "live" if args.live else "scripted", "passes": passes, "rows": rows}
        print(json.dumps(report, indent=2))
        if args.json:
            Path(args.json).write_text(json.dumps(report, indent=2) + "\n")
        return 1 if provider and provider.errors else 0


if __name__ == "__main__":
    sys.exit(main())
