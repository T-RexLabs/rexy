#!/usr/bin/env python3
"""Exercise append-only native tool history through a real TUI and server.

The loopback provider checks the actual chat request bodies, not a reconstructed
projection. The workspace starts empty, then gets a Git repository and a small
Go project through real workspace tools. No live model account is used.
"""

import argparse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import tempfile
import threading
import time

import native_provider

SPEC = importlib.util.spec_from_file_location(
    "terminal_fixture", Path(__file__).with_name("check-tui-recovery.py")
)
TERMINAL = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(TERMINAL)

SESSION = "native-prefix"
DATABASE = "workspace-" + "[0-9a-f]" * 64 + ".sqlite3"
PROMPT = "Create a small Go IRC project foundation, then inspect the files."
DONE = "Native prefix fixture complete."
REOPENED = "Restart preserved native history."
FILES = {
    "go.mod": "module fixture/ircd\n\ngo 1.24.2\n",
    "cmd/ircd/main.go": 'package main\n\nimport "fmt"\n\nfunc main() { fmt.Println("IRC foundation") }\n',
    "mise.toml": '[tools]\ngo = "1.24.2"\n',
    "README.md": "# IRC foundation\nA local fixture for native tool history.\n",
}


def call(name, **arguments):
    return {"name": name, "arguments": arguments}


def edit(path):
    return call("workspace.edit", path=path, content=FILES[path], preview=False)


def read(path):
    return call("workspace.read", path=path)


def tools(*calls):
    return {"finish": "turn_tools", "calls": calls}


STEPS = [
    tools(call("workspace.list", path=".")),
    tools(edit("go.mod")),
    tools(edit("cmd/ircd/main.go")),
    tools(read("go.mod"), read("cmd/ircd/main.go")),
    tools(edit("mise.toml"), edit("README.md")),
    tools(read("mise.toml"), read("README.md")),
    {"finish": "reply", "text": DONE},
    {"finish": "reply", "text": REOPENED},
]


def stable_messages(body):
    messages = body["messages"]
    assert messages[-1]["role"] == "user" and "<rexy:work_state" in messages[-1]["content"]
    return messages[:-1]


def encoded(value):
    return json.dumps(value, ensure_ascii=False, separators=(",", ":")).encode()


def batches(messages):
    sizes = []
    index = 0
    while index < len(messages):
        message = messages[index]
        calls = message.get("tool_calls", [])
        if not calls:
            assert message["role"] != "tool", "orphan native tool result"
            index += 1
            continue
        assert message["role"] == "assistant"
        ids = [call["id"] for call in calls]
        following = messages[index + 1:index + 1 + len(ids)]
        assert [item["role"] for item in following] == ["tool"] * len(ids)
        assert [item["tool_call_id"] for item in following] == ids
        sizes.append(len(ids))
        index += 1 + len(ids)
    return sizes


class Provider(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_POST(self):
        try:
            body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            step = len(self.server.requests)
            self.server.requests.append(body)
            assert step < len(STEPS), "unexpected extra model call"
            stable = stable_messages(body)
            if step:
                previous = self.server.requests[step - 1]
                prefix = stable_messages(previous)
                assert encoded(stable[:len(prefix)]) == encoded(prefix), (
                    f"request {step + 1} rewrote the preceding stable prefix"
                )
                assert body["tools"] == previous["tools"]
                assert body["prompt_cache_key"] == previous["prompt_cache_key"]
            expected = [len(answer["calls"]) for answer in STEPS[:step] if "calls" in answer]
            assert batches(stable) == expected, (step, batches(stable), expected)
            self.server.prefix_lengths.append(len(stable))
            data, content_type = native_provider.respond(
                body, STEPS[step], {"id": f"prefix-{step}", "model": "prefix-fixture"},
                {"prompt_tokens": 10, "completion_tokens": 3},
            )
            self.send_response(200)
            self.send_header("Content-Type", content_type)
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)
        except Exception as error:
            self.server.errors.append(repr(error))
            self.send_error(500)


def wait_reply(fixture, provider, text):
    deadline = time.monotonic() + 45
    while time.monotonic() < deadline:
        if provider.errors:
            raise RuntimeError(provider.errors[0])
        if text in fixture.capture():
            return
        time.sleep(0.1)
    raise RuntimeError(f"Did not observe {text!r} in the terminal")


def run(root, client, server):
    root.mkdir()
    fixture = TERMINAL.Fixture(root, client, server, attached=False)
    project = root / "simple_irc"
    fixture.project.rename(project)
    fixture.project = project
    assert not list(project.iterdir()), "workspace is not empty before git init"
    subprocess.run(["git", "init", "-q", str(project)], check=True)
    assert list(project.iterdir()) == [project / ".git"]
    provider = ThreadingHTTPServer(("127.0.0.1", 0), Provider)
    provider.requests = []
    provider.prefix_lengths = []
    provider.errors = []
    thread = threading.Thread(target=provider.serve_forever, daemon=True)
    thread.start()

    config = root / "user.lua"
    config.write_text(
        'return { conversation = { provider = "openai", model = "prefix-fixture", '
        f'endpoint = "http://127.0.0.1:{provider.server_port}/v1/chat/completions", '
        'credential_env = "REXY_TEST_PROVIDER_KEY" }, '
        'permissions = { host = false }, worker = { model_context_tokens = 65536 } }\n'
    )
    fixture.env.update(REXY_TEST_PROVIDER_KEY="local-fixture", REXY_TASK_VERIFICATION="off",
                       REXY_IMPROVEMENT_AUTOMATION="off")
    fixture.env["REXY_MACOS_SANDBOX_DIR"] = str(root / "no-sandbox")
    fixture.env["REXY_WINDOWS_SANDBOX_DIR"] = str(root / "no-sandbox")
    for name in ("REXY_TASK_REGISTRY", "REXY_GOAL_REGISTRY", "REXY_IMPROVEMENT_SUITE",
                 "REXY_EVALUATION_CONFIG", "OPENAI_API_KEY", "HARNESS_OPENAI_API_KEY",
                 "ANTHROPIC_API_KEY"):
        fixture.env.pop(name, None)
    fixture.client = [
        str(client), "--server", str(server), "--standalone", "--workspace", str(project),
        "--state-dir", str(fixture.state), "--session", SESSION,
        "--config", str(config), "--ui-config", str(root / "ui.lua"),
    ]
    try:
        fixture.start()
        fixture.screen("Write a prompt")
        fixture.submit(PROMPT)
        wait_reply(fixture, provider, DONE)
        for path, text in FILES.items():
            assert (project / path).read_text() == text, path
        fixture.wait(lambda: fixture.rows(DATABASE, "SELECT status FROM runs WHERE session_id=? ORDER BY id DESC LIMIT 1", (SESSION,)) == [("succeeded",)], "settled first run")
        (root / "screen-first.txt").write_text(fixture.capture())
        fixture.close()

        fixture.start()
        fixture.screen(DONE)
        fixture.submit("Confirm the saved work after restart.")
        wait_reply(fixture, provider, REOPENED)
        fixture.wait(lambda: fixture.rows(DATABASE, "SELECT status FROM runs WHERE session_id=? ORDER BY id DESC LIMIT 1", (SESSION,)) == [("succeeded",)], "settled reopened run")
        (root / "screen-reopened.txt").write_text(fixture.capture())
        counts = dict(fixture.rows(
            DATABASE,
            "SELECT kind,count(*) FROM events WHERE session_id=? GROUP BY kind", (SESSION,),
        ))
        assert counts["model_output"] == len(STEPS), counts
        assert counts["tool_result"] == 9, counts
        assert counts["run_started"] == counts["run_ended"] == 2, counts
        assert not counts.get("context_compacted"), counts
        states = fixture.rows(
            DATABASE, "SELECT state,count(*) FROM actions WHERE session_id=? GROUP BY state",
            (SESSION,),
        )
        assert states == [("succeeded", 9)], states
        turn_sizes = [size for (size,) in fixture.rows(
            DATABASE,
            "SELECT count(*) FROM actions WHERE session_id=? GROUP BY turn_input_sequence ORDER BY turn_input_sequence",
            (SESSION,),
        )]
        assert turn_sizes == [1, 1, 1, 2, 2, 2], turn_sizes
        assert not provider.errors, provider.errors
        assert len(provider.requests) == len(STEPS), len(provider.requests)
        report = {"requests": len(provider.requests), "unchanged_prefix_transitions": len(STEPS) - 1,
                  "stable_message_counts": provider.prefix_lengths, "tool_results": counts["tool_result"],
                  "persisted_turn_batch_sizes": turn_sizes, "workspace": str(project), "git_initialized": True, "reopened": True}
        (root / "report.json").write_text(json.dumps(report, indent=2) + "\n")
        print(json.dumps(report), flush=True)
    finally:
        try:
            try:
                (root / "screen-last.txt").write_text(fixture.capture())
            except subprocess.CalledProcessError:
                pass
            (root / "requests.json").write_text(json.dumps(provider.requests, indent=2) + "\n")
            if provider.errors:
                (root / "errors.txt").write_text("\n".join(provider.errors) + "\n")
        finally:
            fixture.close()
            provider.shutdown()
            provider.server_close()
            thread.join(timeout=5)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("client", type=Path)
    parser.add_argument("server", type=Path)
    parser.add_argument("--root", type=Path, help="New directory to retain workspace and evidence")
    args = parser.parse_args()
    if args.root:
        run(args.root.resolve(), args.client.resolve(), args.server.resolve())
    else:
        with tempfile.TemporaryDirectory(prefix="rexy-prefix-") as directory:
            run(Path(directory) / "fixture", args.client.resolve(), args.server.resolve())


if __name__ == "__main__":
    main()
